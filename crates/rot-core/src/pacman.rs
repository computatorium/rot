//! pacman integration through its stable command-line interface.
//!
//! Queries are unprivileged. Transactions always run through pacman itself
//! (elevated with sudo) so its locking, hooks and prompts stay authoritative.
//! Rot never runs `pacman -Sy` without `-u`: Arch does not support partial
//! upgrades.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Package {
    pub repo: String,
    pub name: String,
    pub version: String,
    pub installed: bool,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Update {
    pub name: String,
    pub from: String,
    pub to: String,
}

fn query(args: &[&str]) -> Result<String> {
    let f = Cmd::tool("pacman")?
        .args(args)
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())?;
    // pacman -Q exits 1 when nothing matches; treat as empty.
    if !f.success() && !f.stderr.is_empty() {
        bail!(f.describe_failure("pacman"));
    }
    Ok(f.stdout_str())
}

fn names(out: &str) -> BTreeSet<String> {
    out.lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// All installed package names.
pub fn installed() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qq"])?))
}

/// Explicitly installed package names.
pub fn explicit() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qqe"])?))
}

/// Orphans: installed as dependencies, no longer required.
pub fn orphans() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qqdt"])?))
}

/// Foreign packages (AUR or locally built).
pub fn foreign() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qqm"])?))
}

/// Members of a pacman group (e.g. `xfce4`); empty if it is not a group.
pub fn group_members(group: &str) -> Result<BTreeSet<String>> {
    let out = query(&["-Sgq", "--", group])?;
    Ok(names(&out))
}

/// Parse `pacman -Ss` output.
pub fn parse_search(out: &str) -> Vec<Package> {
    let mut v: Vec<Package> = Vec::new();
    for line in out.lines() {
        if let Some(desc) = line.strip_prefix("    ") {
            if let Some(p) = v.last_mut() {
                p.description = desc.trim().to_string();
            }
            continue;
        }
        let mut it = line.split_whitespace();
        let (Some(rn), Some(ver)) = (it.next(), it.next()) else {
            continue;
        };
        let Some((repo, name)) = rn.split_once('/') else {
            continue;
        };
        v.push(Package {
            repo: repo.into(),
            name: name.into(),
            version: ver.into(),
            installed: line.contains("[installed"),
            description: String::new(),
        });
    }
    v
}

pub fn search(terms: &[String]) -> Result<Vec<Package>> {
    let mut args = vec!["-Ss", "--"];
    args.extend(terms.iter().map(String::as_str));
    Ok(parse_search(&query(&args)?))
}

/// `pacman -Si`/`-Qi` raw information for display.
pub fn info(name: &str) -> Result<String> {
    if !crate::catalog::valid_package_name(name) {
        bail!("invalid package name {name:?}");
    }
    let local = query(&["-Qi", "--", name]).unwrap_or_default();
    if !local.trim().is_empty() {
        return Ok(local);
    }
    let out = query(&["-Si", "--", name])?;
    if out.trim().is_empty() {
        bail!("no package named {name}");
    }
    Ok(out)
}

/// Parse `checkupdates` output (`name old -> new`).
pub fn parse_updates(out: &str) -> Vec<Update> {
    out.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            (p.len() == 4 && p[2] == "->").then(|| Update {
                name: p[0].into(),
                from: p[1].into(),
                to: p[3].into(),
            })
        })
        .collect()
}

/// Pending updates without touching the system sync database
/// (`checkupdates` from pacman-contrib syncs into a private copy).
pub fn pending_updates() -> Result<Vec<Update>> {
    let f = Cmd::tool("checkupdates")?
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())?;
    // exit 2 = no updates
    match f.status.code() {
        Some(0) => Ok(parse_updates(&f.stdout_str())),
        Some(2) => Ok(Vec::new()),
        _ => bail!(f.describe_failure("checkupdates")),
    }
}

/// A pacman transaction; built here so every entry point uses the same
/// safe argument vectors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transaction {
    /// `pacman -Syu [pkgs]`: a full upgrade, optionally installing packages.
    Upgrade { install: Vec<String> },
    /// `pacman -S --needed pkgs` against the current sync database.
    Install(Vec<String>),
    /// `pacman -Rs pkgs` (with dependencies no longer needed).
    Remove(Vec<String>),
    /// `paccache -rk N` then removal of uninstalled-package caches.
    CleanCache { keep: u32 },
}

impl Transaction {
    fn packages(&self) -> &[String] {
        match self {
            Transaction::Upgrade { install } => install,
            Transaction::Install(p) | Transaction::Remove(p) => p,
            Transaction::CleanCache { .. } => &[],
        }
    }

    /// Check every package name, so nothing user- or file-supplied can be
    /// read as a pacman option.
    pub fn validate(&self) -> Result<()> {
        if let Some(p) = self
            .packages()
            .iter()
            .find(|p| !crate::catalog::valid_package_name(p))
        {
            bail!("invalid package name {p:?}");
        }
        if matches!(self, Transaction::Install(p) | Transaction::Remove(p) if p.is_empty()) {
            bail!("no packages given");
        }
        Ok(())
    }

    /// The argument vector. Options come first; package names follow `--`.
    pub fn argv(&self, no_confirm: bool) -> Vec<String> {
        let (program, opts): (&str, &[&str]) = match self {
            Transaction::Upgrade { .. } => ("pacman", &["-Syu"]),
            Transaction::Install(_) => ("pacman", &["-S", "--needed"]),
            Transaction::Remove(_) => ("pacman", &["-Rs"]),
            Transaction::CleanCache { keep } => {
                return vec!["paccache".into(), "-r".into(), format!("-k{keep}")];
            }
        };
        let mut a: Vec<String> = std::iter::once(program)
            .chain(opts.iter().copied())
            .map(String::from)
            .collect();
        if no_confirm {
            a.push("--noconfirm".into());
        }
        let pkgs = self.packages();
        if !pkgs.is_empty() {
            a.push("--".into());
            a.extend(pkgs.iter().cloned());
        }
        a
    }

    /// Run interactively on the terminal: pacman shows its own preview and
    /// confirmation unless `no_confirm`.
    pub fn run(&self, no_confirm: bool) -> Result<()> {
        self.validate()?;
        let argv = self.argv(no_confirm);
        let status = Cmd::tool(&argv[0])?
            .args(&argv[1..])
            .elevate(Elevation::Sudo { interactive: true })
            .interactive()
            .run_attached(&CancelToken::new())?;
        if !status.success() {
            bail!("{} failed ({status})", argv[0]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search() {
        let out = "extra/foot 1.21.0-1 [installed]\n    Fast, lightweight Wayland terminal\nextra/foot-terminfo 1.21.0-1\n    Terminfo for foot\n";
        let v = parse_search(out);
        assert_eq!(v.len(), 2);
        assert!(v[0].installed && !v[1].installed);
        assert_eq!(v[0].repo, "extra");
        assert_eq!(v[1].description, "Terminfo for foot");
    }

    #[test]
    fn parses_updates() {
        let v = parse_updates("linux 6.1-1 -> 6.2-1\ngarbage\n");
        assert_eq!(
            v,
            vec![Update {
                name: "linux".into(),
                from: "6.1-1".into(),
                to: "6.2-1".into()
            }]
        );
    }

    #[test]
    fn never_partial_upgrade() {
        for t in [
            Transaction::Upgrade {
                install: vec!["x".into()],
            },
            Transaction::Install(vec!["x".into()]),
            Transaction::Remove(vec!["x".into()]),
        ] {
            let a = t.argv(false);
            assert!(!a.iter().any(|s| s == "-Sy"), "{a:?}");
            assert_eq!(a[a.len() - 2], "--", "{a:?}");
        }
        assert!(
            Transaction::Install(vec!["--root=/".into()])
                .validate()
                .is_err()
        );
        assert!(Transaction::Remove(vec![]).validate().is_err());
    }
}
