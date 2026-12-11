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

#[derive(Clone, Copy)]
enum Local {
    System,

    Empty,
}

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

    fn synced(config: Option<&str>, local: Local) -> Result<ScratchDb> {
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
        db.refresh(local)?;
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
                std::fs::copy(e.path(), &to).with_context(|| {
                    format!("copying {} to {}", e.path().display(), to.display())
                })?;
            }
        }
        Ok(())
    }

    fn refresh(&self, local: Local) -> Result<()> {
        let link = self.dir.join("local");
        match local {
            Local::System => {
                let system = std::path::Path::new(SYSTEM_DB).join("local");
                std::os::unix::fs::symlink(&system, &link).with_context(|| {
                    format!("linking {} to {}", link.display(), system.display())
                })?;
            }
            Local::Empty => std::fs::create_dir(&link)
                .with_context(|| format!("creating {}", link.display()))?,
        }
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
        SyncDb::load(Some(ScratchDb::synced(Some(config), Local::Empty)?))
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

    pub fn install_size(&self, packages: &BTreeSet<String>) -> Result<InstallSize> {
        let mut args = vec!["-Sp", "--noconfirm", "--print-format", "%r/%n %s", "--"];
        args.extend(packages.iter().map(String::as_str));
        let f = self.pacman(&args)?;
        if !f.success() {
            bail!(f.describe_failure("pacman -Sp"));
        }
        let mut download = 0u64;
        let mut targets = Vec::new();
        for line in f.stdout_str().lines() {
            let mut it = line.split_whitespace();
            if let (Some(t), Some(size)) =
                (it.next(), it.next().and_then(|n| n.parse::<u64>().ok()))
            {
                download = download.saturating_add(size);
                targets.push(t.to_string());
            }
        }
        let mut args = vec!["-Si", "--"];
        args.extend(targets.iter().map(String::as_str));
        let f = self.pacman(&args)?;
        if !f.success() {
            bail!(f.describe_failure("pacman -Si"));
        }
        let installed = f
            .stdout_str()
            .lines()
            .filter_map(|l| l.split_once(':'))
            .filter(|(k, _)| k.trim() == "Installed Size")
            .filter_map(|(_, v)| parse_size(v))
            .fold(0u64, u64::saturating_add);
        Ok(InstallSize {
            download,
            installed,
        })
    }

    pub fn keyrings(&self, installed: &BTreeSet<String>) -> Vec<String> {
        keyrings_in(installed)
            .into_iter()
            .filter(|k| self.names.contains(k))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallSize {
    pub download: u64,
    pub installed: u64,
}

fn parse_size(text: &str) -> Option<u64> {
    let mut it = text.split_whitespace();
    let n: f64 = it.next()?.parse().ok()?;
    let unit: f64 = match it.next()? {
        "B" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * unit) as u64)
}

pub const ROT_REPO: &str = "rot";

pub const ROT_KEYRING: &str = "rot-keyring";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RotRepo {
    Absent,

    Unreachable(Vec<String>),

    Reachable,
}

fn section(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']')
}

fn rot_servers(conf: &str) -> Option<Vec<String>> {
    let mut inside = false;
    let mut found = false;
    let mut out = Vec::new();
    for line in conf.lines() {
        if let Some(name) = section(line) {
            inside = name == ROT_REPO;
            found |= inside;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "Server" => out.push(v.trim().to_string()),
            "Include" => out.extend(
                rot_sys::fsutil::read_capped(std::path::Path::new(v.trim()), 1 << 20)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|l| l.split_once('='))
                    .filter(|(k, _)| k.trim() == "Server")
                    .map(|(_, v)| v.trim().to_string()),
            ),
            _ => {}
        }
    }
    found.then(|| {
        out.into_iter()
            .map(|s| {
                s.replace("$repo", ROT_REPO)
                    .replace("$arch", std::env::consts::ARCH)
            })
            .collect()
    })
}

fn serves_rot_db(server: &str) -> bool {
    let db = format!("{}/{ROT_REPO}.db", server.trim_end_matches('/'));
    if let Some(path) = db.strip_prefix("file://") {
        return std::path::Path::new(path).is_file();
    }
    let cancel = CancelToken::new();
    let req = rot_sys::http::Request::new(rot_sys::http::Method::Get, &db, &[], &cancel)
        .within(std::time::Duration::from_secs(10));
    rot_sys::http::body(&req, "the Rot package database", 64 << 20).is_ok()
}

impl RotRepo {
    pub fn probe(conf: &str) -> RotRepo {
        match rot_servers(conf) {
            None => RotRepo::Absent,
            Some(servers) if servers.iter().any(|s| serves_rot_db(s)) => RotRepo::Reachable,
            Some(servers) => RotRepo::Unreachable(servers),
        }
    }

    pub fn system() -> RotRepo {
        static PROBED: std::sync::OnceLock<RotRepo> = std::sync::OnceLock::new();
        PROBED
            .get_or_init(|| {
                RotRepo::probe(
                    &rot_sys::fsutil::read_capped(std::path::Path::new(CONFIG), 1 << 20)
                        .unwrap_or_default(),
                )
            })
            .clone()
    }

    pub fn update_note(&self, installed: &BTreeSet<String>) -> Option<String> {
        match self {
            RotRepo::Reachable => None,
            RotRepo::Absent => installed.iter().any(|p| p.starts_with("rot-")).then(|| {
                format!(
                    "Rot's own packages were not checked for updates: {CONFIG} has no [{ROT_REPO}] repository (Rot's repository is not published yet). Arch packages are updated as usual."
                )
            }),
            RotRepo::Unreachable(servers) => Some(format!(
                "Rot's own packages were not checked for updates: the Rot repository could not be reached ({}). Arch packages are updated without it; run the update again later for Rot's packages.",
                if servers.is_empty() {
                    format!("[{ROT_REPO}] in {CONFIG} names no server")
                } else {
                    servers.join(", ")
                }
            )),
        }
    }
}

pub fn conf_without_rot(conf: &str) -> String {
    let lines: Vec<&str> = conf.lines().collect();
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    for (i, line) in lines.iter().enumerate() {
        if section(line) == Some(ROT_REPO) {
            skipping = true;
            if out
                .last()
                .is_some_and(|l| l.trim_start().starts_with('#') && l.ends_with("(Rot)"))
            {
                out.pop();
            }
            continue;
        }
        if skipping {
            let t = line.trim();
            let next_section = t.starts_with('[')
                || (t.starts_with('#')
                    && lines.get(i + 1).is_some_and(|n| n.trim().starts_with('[')));
            if next_section {
                skipping = false;
            } else {
                continue;
            }
        }
        out.push(line);
    }
    let mut s = out.join("\n");
    while s.ends_with('\n') {
        s.pop();
    }
    s.push('\n');
    s
}

fn write_conf_without_rot() -> Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let conf = rot_sys::fsutil::read_capped(std::path::Path::new(CONFIG), 1 << 20)
        .with_context(|| format!("reading {CONFIG}"))?;
    let dir = if rot_sys::tools::is_root() {
        std::path::PathBuf::from("/run/rot-update")
    } else {
        rot_sys::fsutil::xdg_runtime_dir()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "the Rot repository cannot be reached and XDG_RUNTIME_DIR is not set, so the update cannot be prepared without it; log in to a session or run the update as root"
                )
            })?
            .join("rot")
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join("pacman.conf");
    rot_sys::fsutil::atomic_write(&path, conf_without_rot(&conf).as_bytes(), 0o644)?;
    Ok(path)
}

pub const KEYRING_DB: &str = "/var/lib/rot/keyring-sync";

pub fn snapshot_note() -> Option<&'static str> {
    (!std::path::Path::new(SNAPPER_ROOT_CONFIG).exists()).then_some(
        "No snapshot is taken before this update: the root file system is not set up for snapshots (btrfs with snapper).",
    )
}

const KEYRINGS: [&str; 3] = ["archlinux-keyring", "archlinuxarm-keyring", ROT_KEYRING];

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

struct Planned {
    notes: Vec<String>,
    steps: Vec<(String, Vec<String>)>,
}

pub struct Commands {
    pub notes: Vec<String>,
    pub argv: Vec<Vec<String>>,
}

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

    fn labeled(&self, no_confirm: bool, extra: &[&str]) -> Result<Planned> {
        let mut all: Vec<(String, Vec<String>)> = Vec::new();
        let mut notes = Vec::new();
        let mut config: Vec<String> = Vec::new();
        let words = |w: &[&str]| -> Vec<String> { w.iter().map(|s| s.to_string()).collect() };
        if matches!(self, Transaction::Upgrade { .. }) {
            let have = installed()?;
            if std::path::Path::new(SNAPPER_ROOT_CONFIG).exists() && !have.contains(SNAP_PAC) {
                all.push((
                    "Snapshot the system before the update".into(),
                    crate::snapshot::pre_update_argv(crate::snapshot::DEFAULT_CONFIG)?,
                ));
            }
            let rot = RotRepo::system();
            notes.extend(rot.update_note(&have));
            if matches!(rot, RotRepo::Unreachable(_)) {
                config = vec![
                    "--config".into(),
                    write_conf_without_rot()?.display().to_string(),
                ];
            }
            let keyrings: Vec<String> = SyncDb::system()
                .map(|db| db.keyrings(&have))
                .unwrap_or_default()
                .into_iter()
                .filter(|k| rot == RotRepo::Reachable || k != ROT_KEYRING)
                .collect();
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
                let mut a = vec!["pacman".to_string()];
                a.extend(config.iter().cloned());
                a.extend(words(&["--dbpath", KEYRING_DB, "-Sy", "--needed"]));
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
        let mut main = self.argv_with(no_confirm, extra);
        if main.first().is_some_and(|p| p == "pacman") {
            main.splice(1..1, config);
        }
        all.push((String::new(), main));
        Ok(Planned { notes, steps: all })
    }

    pub fn commands(&self, no_confirm: bool, extra: &[&str]) -> Result<Commands> {
        let planned = self.labeled(no_confirm, extra)?;
        Ok(Commands {
            notes: planned.notes,
            argv: planned.steps.into_iter().map(|(_, a)| a).collect(),
        })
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
            Transaction::Upgrade { .. } => Some(ScratchDb::synced(
                match RotRepo::system() {
                    RotRepo::Unreachable(_) => Some(conf_without_rot(
                        &rot_sys::fsutil::read_capped(std::path::Path::new(CONFIG), 1 << 20)
                            .with_context(|| format!("reading {CONFIG}"))?,
                    )),
                    _ => None,
                }
                .as_deref(),
                Local::System,
            )?),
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
            .steps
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
        let commands = self.commands(no_confirm, &[])?;
        for n in &commands.notes {
            eprintln!("{n}");
        }
        for argv in commands.argv {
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
