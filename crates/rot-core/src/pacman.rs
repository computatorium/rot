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

pub fn query(args: &[&str]) -> Result<String> {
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

/// Which of `deps` no installed package satisfies (`pacman -T`: package
/// names and their provides, so `mesa` satisfies `libva-mesa-driver`).
/// Invalid names are returned as unsatisfied.
pub fn unsatisfied(deps: &[String]) -> Result<Vec<String>> {
    let (valid, mut bad): (Vec<&String>, Vec<&String>) = deps
        .iter()
        .partition(|d| crate::catalog::valid_package_name(d));
    let mut out = Vec::new();
    if !valid.is_empty() {
        let mut args = vec!["-T", "--"];
        args.extend(valid.iter().map(|s| s.as_str()));
        out = names(&query(&args)?).into_iter().collect();
    }
    out.extend(bad.drain(..).cloned());
    Ok(out)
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

/// `pacman -Qei` (explicitly installed) or `-Qdti` (orphans) as raw
/// information blocks, read-only.
pub fn installed_info(orphans: bool) -> Result<String> {
    query(&[if orphans { "-Qdti" } else { "-Qei" }])
}

/// Whether `[multilib]` is enabled in pacman.conf.
pub fn multilib_enabled() -> bool {
    rot_sys::fsutil::read_capped(std::path::Path::new("/etc/pacman.conf"), 1 << 20)
        .map(|t| t.lines().any(|l| l.trim() == "[multilib]"))
        .unwrap_or(false)
}

/// pacman's database lock.
pub const DB_LOCK: &str = "/var/lib/pacman/db.lck";

/// Another package manager (or a crashed one) holds the database lock.
pub fn is_locked() -> bool {
    std::path::Path::new(DB_LOCK).exists()
}

/// Programs that take pacman's database lock (directly or through
/// libalpm), matched against `/proc/<pid>/comm` (15 characters at most).
const LOCK_TAKERS: &[&str] = &[
    "pacman",
    "paru",
    "yay",
    "pikaur",
    "aura",
    "trizen",
    "pamac",
    "pamac-daemon",
    "packagekitd",
    "pacstrap",
    "checkupdates",
];

/// The first running program that may hold the database lock, as
/// `name (pid N)`. Reads `/proc` only.
pub fn package_manager_running() -> Option<String> {
    let rd = std::fs::read_dir("/proc").ok()?;
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        if let Some(comm) = rot_sys::fsutil::read_attr(e.path().join("comm"))
            && LOCK_TAKERS.contains(&comm.as_str())
        {
            return Some(format!("{comm} (pid {pid})"));
        }
    }
    None
}

/// State of pacman's database lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockState {
    Free,
    /// Held by a running package manager.
    Held(String),
    /// The lock file exists but nothing that could own it runs: left by a
    /// crashed or killed transaction.
    Stale,
}

/// Minimum age of a lock file before it may be called stale: a package
/// manager that just started may not be visible yet.
pub const STALE_AFTER_SECS: u64 = 10;

pub fn lock_state() -> LockState {
    let Ok(meta) = std::fs::symlink_metadata(DB_LOCK) else {
        return LockState::Free;
    };
    if let Some(p) = package_manager_running() {
        return LockState::Held(p);
    }
    let age = meta
        .modified()
        .ok()
        .and_then(|m| m.elapsed().ok())
        .map_or(u64::MAX, |d| d.as_secs());
    if age < STALE_AFTER_SECS {
        LockState::Held("a package operation that just started".into())
    } else {
        LockState::Stale
    }
}

/// Whether pacman's error output says the database lock is held.
pub fn lock_error(text: &str) -> bool {
    text.contains("unable to lock database") || text.contains("db.lck")
}

/// Parse `checkupdates` output (`name old -> new`).
pub fn parse_updates(out: &str) -> Vec<Update> {
    out.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            match p.as_slice() {
                [name, from, "->", to] => Some(Update {
                    name: (*name).into(),
                    from: (*from).into(),
                    to: (*to).into(),
                }),
                _ => None,
            }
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

/// Where `rot update --check --record` (rot-update-check.timer) keeps the
/// pending updates it found; read by `rot status`, Settings and Software.
pub const UPDATES_STATE: &str = "/var/lib/rot/updates.json";

/// The recorded result of a background update check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Recorded {
    /// Unix seconds.
    pub checked: u64,
    pub updates: Vec<Update>,
}

impl Recorded {
    /// Read a record (`None` if there is none yet); bounded, never panics.
    pub fn load(path: &std::path::Path) -> Result<Option<Recorded>> {
        let Some(text) = rot_sys::fsutil::read_opt(path)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&text).map_err(|e| {
            anyhow::anyhow!("{} is unreadable: {e}", path.display())
        })?))
    }

    /// Check now and write the record atomically into `dir/updates.json`.
    pub fn record(dir: &std::path::Path) -> Result<Recorded> {
        let r = Recorded {
            checked: crate::fmt::now().max(0) as u64,
            updates: pending_updates()?,
        };
        rot_sys::fsutil::atomic_write(&dir.join("updates.json"), &serde_json::to_vec(&r)?, 0o644)?;
        Ok(r)
    }
}

/// `--print-format` of previews: name, version, repository, size in bytes.
pub const PRINT_FORMAT: &str = "%n %v %r %s";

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
        self.argv_with(no_confirm, &[])
    }

    /// Like [`Transaction::argv`] with more options (before the `--`).
    pub fn argv_with(&self, no_confirm: bool, extra: &[&str]) -> Vec<String> {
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
        a.extend(extra.iter().map(|e| e.to_string()));
        let pkgs = self.packages();
        if !pkgs.is_empty() {
            a.push("--".into());
            a.extend(pkgs.iter().cloned());
        }
        a
    }

    /// Read-only preview (`--print`, no root): one `name version repo size`
    /// line per package the transaction would install, upgrade or remove,
    /// dependencies included. `Upgrade` previews against the current sync
    /// database (`-Su`): a refresh needs root.
    pub fn preview_argv(&self) -> Result<Vec<String>> {
        self.validate()?;
        let (opts, pkgs): (&[&str], &[String]) = match self {
            Transaction::Upgrade { install } => (&["-Su"], install),
            Transaction::Install(p) => (&["-S", "--needed"], p),
            Transaction::Remove(p) => (&["-Rs"], p),
            Transaction::CleanCache { .. } => bail!("nothing to preview"),
        };
        let mut a = vec!["pacman".to_string()];
        a.extend(opts.iter().map(|s| s.to_string()));
        a.extend([
            "--print".into(),
            "--print-format".into(),
            PRINT_FORMAT.into(),
        ]);
        if !pkgs.is_empty() {
            a.push("--".into());
            a.extend(pkgs.iter().cloned());
        }
        Ok(a)
    }

    /// Run [`Transaction::preview_argv`] and return pacman's output.
    pub fn preview(&self) -> Result<String> {
        let argv = self.preview_argv()?;
        let (program, args) = argv
            .split_first()
            .ok_or_else(|| anyhow::anyhow!("pacman preview: empty command"))?;
        let f = Cmd::tool(program)?
            .args(args)
            .env("LC_ALL", "C")
            .capture(&CancelToken::new())?;
        if !f.success() {
            bail!(f.describe_failure("pacman preview"));
        }
        Ok(f.stdout_str())
    }

    /// The transaction as a [`crate::step::Step`] (repairs, previews).
    pub fn step(&self, what: &str) -> Result<crate::step::Step> {
        self.validate()?;
        Ok(match self {
            // paccache asks nothing.
            Transaction::CleanCache { .. } => crate::step::Step::new(what, self.argv(false)).root(),
            _ => crate::step::Step::pacman(what, self.argv(false)),
        })
    }

    /// Run interactively on the terminal: pacman shows its own preview and
    /// confirmation unless `no_confirm`. The exact command is printed to
    /// stderr first.
    pub fn run(&self, no_confirm: bool) -> Result<()> {
        self.validate()?;
        let argv = self.argv(no_confirm);
        eprintln!(
            "Running: {}",
            crate::step::Step::new("", argv.clone())
                .root()
                .display(false)
        );
        let (program, args) = argv
            .split_first()
            .ok_or_else(|| anyhow::anyhow!("pacman: empty command"))?;
        let status = Cmd::tool(program)?
            .args(args)
            .elevate(Elevation::Sudo { interactive: true })
            .interactive()
            .run_attached(&CancelToken::new())?;
        if !status.success() {
            bail!("{program} failed ({status})");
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

    #[test]
    fn preview_argv_is_read_only() {
        let a = Transaction::Upgrade {
            install: vec!["vim".into()],
        }
        .preview_argv()
        .unwrap();
        assert_eq!(
            a,
            [
                "pacman",
                "-Su",
                "--print",
                "--print-format",
                "%n %v %r %s",
                "--",
                "vim"
            ]
        );
        let r = Transaction::Remove(vec!["vim".into()])
            .preview_argv()
            .unwrap();
        assert!(r.contains(&"-Rs".to_string()) && r.contains(&"--print".to_string()));
        assert!(!r.iter().any(|s| s == "-Sy" || s == "--noconfirm"));
        assert!(
            Transaction::Install(vec!["-r".into()])
                .preview_argv()
                .is_err()
        );
    }

    #[test]
    fn extra_options_come_before_names() {
        let a = Transaction::Install(vec!["vim".into()]).argv_with(true, &["--noprogressbar"]);
        assert_eq!(
            a,
            [
                "pacman",
                "-S",
                "--needed",
                "--noconfirm",
                "--noprogressbar",
                "--",
                "vim"
            ]
        );
    }

    #[test]
    fn lock_errors() {
        assert!(lock_error(
            "error: failed to init transaction (unable to lock database)"
        ));
        assert!(!lock_error("error: target not found: foo"));
    }
}
