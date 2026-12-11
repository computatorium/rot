use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};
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

const SYSTEM_DB: &str = "/var/lib/pacman";

pub const CONFIG: &str = "/etc/pacman.conf";

struct ScratchDb {
    dir: std::path::PathBuf,
    config: Option<std::path::PathBuf>,
}

impl ScratchDb {
    fn path(&self) -> &std::path::Path {
        &self.dir
    }

    fn args(&self) -> Vec<std::ffi::OsString> {
        let mut a = vec!["--dbpath".into(), self.dir.clone().into_os_string()];
        if let Some(c) = &self.config {
            a.extend(["--config".into(), c.clone().into_os_string()]);
        }
        a
    }

    fn synced(config: Option<&str>) -> Result<ScratchDb> {
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rot-pacman-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o755)
            .create(&dir)
            .with_context(|| format!("creating {}", dir.display()))?;
        let mut db = ScratchDb { dir, config: None };
        if let Some(text) = config {
            let path = db.dir.join("pacman.conf");
            rot_sys::fsutil::atomic_write(&path, text.as_bytes(), 0o644)?;
            db.config = Some(path);
        }
        db.refresh()?;
        Ok(db)
    }

    fn seed(&self, sync: &std::path::Path) -> Result<()> {
        let system = std::path::Path::new(SYSTEM_DB).join("sync");
        let entries = match std::fs::read_dir(&system) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", system.display())),
        };
        for e in entries.flatten() {
            if e.path().extension().is_some_and(|x| x == "db") {
                let to = sync.join(e.file_name());
                std::fs::copy(e.path(), &to)
                    .with_context(|| format!("copying {} to {}", e.path().display(), to.display()))?;
            }
        }
        Ok(())
    }

    fn refresh(&self) -> Result<()> {
        let local = std::path::Path::new(SYSTEM_DB).join("local");
        let link = self.dir.join("local");
        std::os::unix::fs::symlink(&local, &link)
            .with_context(|| format!("linking {} to {}", link.display(), local.display()))?;
        let sync = self.dir.join("sync");
        std::fs::create_dir(&sync).with_context(|| format!("creating {}", sync.display()))?;
        self.seed(&sync)?;
        let f = Cmd::tool("pacman")?
            .arg("-Sy")
            .args(self.args())
            .args(["--logfile", "/dev/null"])
            .env("LC_ALL", "C")
            .timeout(std::time::Duration::from_secs(600))
            .capture(&CancelToken::new())?;
        if !f.success() {
            bail!(
                "{}. Check the network connection and the mirrors in /etc/pacman.d/mirrorlist.",
                f.describe_failure("pacman -Sy (package databases)")
            );
        }
        Ok(())
    }
}

impl Drop for ScratchDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct SyncDb {
    names: BTreeSet<String>,
    scratch: Option<ScratchDb>,
}

impl SyncDb {
    pub fn system() -> Result<SyncDb> {
        SyncDb::load(None)
    }

    pub fn refreshed(config: &str) -> Result<SyncDb> {
        SyncDb::load(Some(ScratchDb::synced(Some(config))?))
    }

    fn pacman(&self, args: &[&str]) -> Result<rot_sys::process::Finished> {
        let mut c = Cmd::tool("pacman")?;
        if let Some(db) = &self.scratch {
            c = c.args(db.args());
        }
        c.args(args).env("LC_ALL", "C").capture(&CancelToken::new())
    }

    fn load(scratch: Option<ScratchDb>) -> Result<SyncDb> {
        let mut db = SyncDb {
            names: BTreeSet::new(),
            scratch,
        };
        for args in [["-Slq"], ["-Sgq"]] {
            let f = db.pacman(&args)?;
            db.names
                .extend(f.stdout_str().lines().map(str::trim).map(String::from));
        }
        db.names.retain(|n| !n.is_empty());
        if db.names.is_empty() {
            bail!("no package database is synchronized (run `sudo pacman -Sy`)");
        }
        Ok(db)
    }

    pub fn resolves(&self, name: &str) -> bool {
        self.names.contains(name)
            || (crate::catalog::valid_package_name(name)
                && self
                    .pacman(&["-Sp", "--print-format", "%n", "--", name])
                    .is_ok_and(|f| f.success()))
    }
}

pub const KEYRING_DB: &str = "/var/lib/rot/keyring-sync";

pub fn snapshot_note() -> Option<&'static str> {
    (!std::path::Path::new(SNAPPER_ROOT_CONFIG).exists()).then_some(
        "No snapshot is taken before this update: the root file system is not set up for snapshots (btrfs with snapper).",
    )
}

const KEYRINGS: [&str; 3] = ["archlinux-keyring", "archlinuxarm-keyring", "rot-keyring"];

pub fn keyrings_in(installed: &BTreeSet<String>) -> Vec<String> {
    KEYRINGS
        .iter()
        .filter(|k| installed.contains(**k))
        .map(|k| k.to_string())
        .collect()
}

pub const SNAPPER_ROOT_CONFIG: &str = "/etc/snapper/configs/root";

const SNAP_PAC: &str = "snap-pac";

pub const PRINT_FORMAT: &str = "%n %v %r %s";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transaction {
    Upgrade { install: Vec<String> },

    Remove(Vec<String>),

    CleanCache { keep: u32 },
}

impl Transaction {
    pub fn install(packages: Vec<String>) -> Transaction {
        Transaction::Upgrade { install: packages }
    }

    fn packages(&self) -> &[String] {
        match self {
            Transaction::Upgrade { install: p } | Transaction::Remove(p) => p,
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
        if matches!(self, Transaction::Remove(p) if p.is_empty()) {
            bail!("no packages given");
        }
        if matches!(self, Transaction::CleanCache { keep: 0 }) {
            bail!("keep at least one cached version of each package");
        }
        Ok(())
    }

    pub fn helper_args(&self) -> Vec<String> {
        let (verb, rest): (&str, Vec<String>) = match self {
            Transaction::Upgrade { install } if install.is_empty() => ("pacman-upgrade", vec![]),
            Transaction::Upgrade { install } => ("pacman-install", install.clone()),
            Transaction::Remove(p) => ("pacman-remove", p.clone()),
            Transaction::CleanCache { keep } => ("pacman-clean-cache", vec![keep.to_string()]),
        };
        std::iter::once(verb.to_string()).chain(rest).collect()
    }

    pub fn argv(&self, no_confirm: bool) -> Vec<String> {
        self.argv_with(no_confirm, &[])
    }

    pub fn argv_with(&self, no_confirm: bool, extra: &[&str]) -> Vec<String> {
        let (program, opts): (&str, &[&str]) = match self {
            Transaction::Upgrade { install } if install.is_empty() => ("pacman", &["-Syu"]),
            Transaction::Upgrade { .. } => ("pacman", &["-Syu", "--needed"]),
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

    fn labeled(&self, no_confirm: bool, extra: &[&str]) -> Result<Vec<(String, Vec<String>)>> {
        let mut all: Vec<(String, Vec<String>)> = Vec::new();
        let words = |w: &[&str]| -> Vec<String> { w.iter().map(|s| s.to_string()).collect() };
        if matches!(self, Transaction::Upgrade { .. }) {
            let have = installed()?;
            if std::path::Path::new(SNAPPER_ROOT_CONFIG).exists() && !have.contains(SNAP_PAC) {
                all.push((
                    "Snapshot the system before the update".into(),
                    crate::snapshot::pre_update_argv(crate::snapshot::DEFAULT_CONFIG)?,
                ));
            }
            let keyrings = keyrings_in(&have);
            if !keyrings.is_empty() {
                let local = format!("{SYSTEM_DB}/local");
                let sync = format!("{KEYRING_DB}/sync");
                let local_link = format!("{KEYRING_DB}/local");
                all.push((
                    "Prepare the separate database for the key refresh".into(),
                    words(&["install", "-d", "-m", "0755", "--", sync.as_str()]),
                ));
                all.push((
                    "Link it to the installed packages".into(),
                    words(&["ln", "-sfn", "--", local.as_str(), local_link.as_str()]),
                ));
                let mut a = words(&["pacman", "--dbpath", KEYRING_DB, "-Sy", "--needed"]);
                if no_confirm {
                    a.push("--noconfirm".into());
                }
                a.extend(extra.iter().map(|e| e.to_string()));
                a.push("--".into());
                a.extend(keyrings);
                all.push((
                    "Refresh the package signing keys (the system's package database is not touched)".into(),
                    a,
                ));
            }
        }
        all.push((String::new(), self.argv_with(no_confirm, extra)));
        Ok(all)
    }

    pub fn commands(&self, no_confirm: bool, extra: &[&str]) -> Result<Vec<Vec<String>>> {
        Ok(self
            .labeled(no_confirm, extra)?
            .into_iter()
            .map(|(_, a)| a)
            .collect())
    }

    pub fn preview_argv(&self) -> Result<Vec<String>> {
        self.validate()?;
        let (opts, pkgs): (&[&str], &[String]) = match self {
            Transaction::Upgrade { install } if install.is_empty() => (&["-Su"], install),
            Transaction::Upgrade { install } => (&["-Su", "--needed"], install),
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
        let mut argv = self.preview_argv()?;
        let scratch = match self {
            Transaction::Upgrade { .. } => Some(ScratchDb::synced(None)?),
            _ => None,
        };
        if let Some(db) = &scratch {
            argv.insert(1, db.path().display().to_string());
            argv.insert(1, "--dbpath".into());
        }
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

    pub fn steps(&self, what: &str) -> Result<Vec<crate::step::Step>> {
        use crate::step::Step;
        self.validate()?;
        if matches!(self, Transaction::CleanCache { .. }) {
            return Ok(vec![Step::new(what, self.argv(false)).root()]);
        }
        Ok(self
            .labeled(false, &[])?
            .into_iter()
            .map(|(label, argv)| match argv.first().map(String::as_str) {
                Some("pacman") if label.is_empty() => Step::pacman(what, argv),
                Some("pacman") => Step::pacman(&label, argv),
                _ => Step::new(&label, argv).root(),
            })
            .collect())
    }

    pub fn run(&self, no_confirm: bool) -> Result<()> {
        self.validate()?;
        if matches!(self, Transaction::Upgrade { .. }) {
            crate::preflight::check()?;
            if let Some(n) = snapshot_note() {
                eprintln!("{n}");
            }
        }
        for argv in self.commands(no_confirm, &[])? {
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
        }
        Ok(())
    }
}
