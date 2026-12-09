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

pub fn installed() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qq"])?))
}

pub fn explicit() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qqe"])?))
}

pub fn orphans() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qqdt"])?))
}

pub fn foreign() -> Result<BTreeSet<String>> {
    Ok(names(&query(&["-Qqm"])?))
}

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

pub fn group_members(group: &str) -> Result<BTreeSet<String>> {
    let out = query(&["-Sgq", "--", group])?;
    Ok(names(&out))
}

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

pub fn installed_info(orphans: bool) -> Result<String> {
    query(&[if orphans { "-Qdti" } else { "-Qei" }])
}

pub fn multilib_enabled() -> bool {
    rot_sys::fsutil::read_capped(std::path::Path::new("/etc/pacman.conf"), 1 << 20)
        .map(|t| t.lines().any(|l| l.trim() == "[multilib]"))
        .unwrap_or(false)
}

pub const DB_LOCK: &str = "/var/lib/pacman/db.lck";

pub fn is_locked() -> bool {
    std::path::Path::new(DB_LOCK).exists()
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockState {
    Free,

    Held(String),

    Stale,
}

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

pub fn lock_error(text: &str) -> bool {
    text.contains("unable to lock database") || text.contains("db.lck")
}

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

pub fn pending_updates() -> Result<Vec<Update>> {
    let f = Cmd::tool("checkupdates")?
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())?;

    match f.status.code() {
        Some(0) => Ok(parse_updates(&f.stdout_str())),
        Some(2) => Ok(Vec::new()),
        _ => bail!(f.describe_failure("checkupdates")),
    }
}

pub const UPDATES_STATE: &str = "/var/lib/rot/updates.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Recorded {
    pub checked: u64,
    pub updates: Vec<Update>,
}

impl Recorded {
    pub fn load(path: &std::path::Path) -> Result<Option<Recorded>> {
        let Some(text) = rot_sys::fsutil::read_opt(path)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&text).map_err(|e| {
            anyhow::anyhow!("{} is unreadable: {e}", path.display())
        })?))
    }

    pub fn record(dir: &std::path::Path) -> Result<Recorded> {
        let r = Recorded {
            checked: crate::fmt::now().max(0) as u64,
            updates: pending_updates()?,
        };
        rot_sys::fsutil::atomic_write(&dir.join("updates.json"), &serde_json::to_vec(&r)?, 0o644)?;
        Ok(r)
    }
}

pub const PRINT_FORMAT: &str = "%n %v %r %s";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transaction {
    Upgrade { install: Vec<String> },

    Install(Vec<String>),

    Remove(Vec<String>),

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

    pub fn argv(&self, no_confirm: bool) -> Vec<String> {
        self.argv_with(no_confirm, &[])
    }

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

    pub fn step(&self, what: &str) -> Result<crate::step::Step> {
        self.validate()?;
        Ok(match self {
            Transaction::CleanCache { .. } => crate::step::Step::new(what, self.argv(false)).root(),
            _ => crate::step::Step::pacman(what, self.argv(false)),
        })
    }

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
