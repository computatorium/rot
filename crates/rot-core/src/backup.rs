//! User data backups with restic.
//!
//! restic over rsync: every run is an atomic, deduplicated, compressed and
//! encrypted snapshot (an interrupted run leaves no half-written copy),
//! `restic check` verifies the repository, retention is one `forget
//! --prune`, and the same commands work for a USB disk, SFTP, S3 or a
//! rest-server. Rot only builds argument vectors from `rot.toml [backup]`;
//! the repository stays a plain restic repository anyone can use without
//! Rot. The repository password is a file (`password_file`), passed by
//! path, never in arguments or the environment.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::step::Step;

/// Tag on every snapshot Rot makes, so retention never touches snapshots
/// made by hand in the same repository.
pub const TAG: &str = "rot";

/// The systemd user timer that runs `rot backup now --scheduled`.
pub const TIMER: &str = "rot-backup.timer";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct BackupConfig {
    /// restic repository: a path (`/run/media/me/disk/backup`) or
    /// `sftp:host:/path`, `s3:…`, `rest:…`. Unset: backups are off.
    pub repository: Option<String>,
    /// File holding the repository password (created by `rot backup init`).
    pub password_file: String,
    /// What to back up; `~` is the home directory.
    pub paths: Vec<String>,
    /// restic `--exclude` patterns.
    pub exclude: Vec<String>,
    /// Retention: snapshots kept per day/week/month; all 0 keeps everything.
    pub keep_daily: u32,
    pub keep_weekly: u32,
    pub keep_monthly: u32,
}

impl Default for BackupConfig {
    fn default() -> Self {
        BackupConfig {
            repository: None,
            password_file: "~/.config/rot/backup-password".into(),
            paths: vec!["~".into()],
            exclude: vec![
                "~/.cache".into(),
                "~/.local/share/Trash".into(),
                "~/.local/share/Steam".into(),
                "~/.var/app/*/cache".into(),
            ],
            keep_daily: 7,
            keep_weekly: 4,
            keep_monthly: 12,
        }
    }
}

fn path_ok(p: &str) -> bool {
    (p == "~" || p.starts_with("~/") || p.starts_with('/')) && !p.chars().any(char::is_control)
}

impl BackupConfig {
    /// Semantic problems as (key, message), for configuration validation.
    pub fn problems(&self) -> Vec<(String, String)> {
        let mut v = Vec::new();
        if let Some(r) = &self.repository
            && (r.trim().is_empty() || r.starts_with('-') || r.chars().any(char::is_control))
        {
            v.push((
                "repository".into(),
                "must be a path or a restic repository URL".into(),
            ));
        }
        if !path_ok(&self.password_file) {
            v.push((
                "password_file".into(),
                "must be an absolute path or start with ~/".into(),
            ));
        }
        if self.paths.is_empty() {
            v.push(("paths".into(), "list at least one path to back up".into()));
        }
        for p in &self.paths {
            if !path_ok(p) {
                v.push((
                    "paths".into(),
                    format!("{p:?} must be absolute or start with ~/"),
                ));
            }
        }
        if self
            .exclude
            .iter()
            .any(|e| e.is_empty() || e.starts_with('-'))
        {
            v.push((
                "exclude".into(),
                "patterns must be non-empty and not start with -".into(),
            ));
        }
        v
    }

    /// The repository, or an error saying how to set one.
    pub fn repository(&self) -> Result<&str> {
        self.repository.as_deref().context(
            "no backup repository is configured: `rot config set backup.repository /path/to/backup-disk/rot`, then `rot backup init`",
        )
    }
}

/// Expand a leading `~` against `home`.
pub fn expand(home: &Path, p: &str) -> PathBuf {
    if p == "~" {
        home.to_path_buf()
    } else if let Some(rest) = p.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(p)
    }
}

/// restic invocations for one configuration.
pub struct Restic {
    repo: String,
    password_file: PathBuf,
    home: PathBuf,
}

impl Restic {
    pub fn new(cfg: &BackupConfig, home: &Path) -> Result<Restic> {
        Ok(Restic {
            repo: cfg.repository()?.to_string(),
            password_file: expand(home, &cfg.password_file),
            home: home.to_path_buf(),
        })
    }

    pub fn password_file(&self) -> &Path {
        &self.password_file
    }

    fn base(&self, sub: &str) -> Vec<String> {
        vec![
            "restic".into(),
            format!("--repo={}", self.repo),
            format!("--password-file={}", self.password_file.display()),
            sub.into(),
        ]
    }

    pub fn init(&self) -> Step {
        Step::new("Create the backup repository", self.base("init"))
    }

    pub fn backup(&self, cfg: &BackupConfig) -> Step {
        let mut a = self.base("backup");
        a.extend([
            format!("--tag={TAG}"),
            "--exclude-caches".into(),
            "--one-file-system".into(),
        ]);
        a.extend(
            cfg.exclude
                .iter()
                .map(|e| format!("--exclude={}", expand(&self.home, e).display())),
        );
        a.push("--".into());
        a.extend(
            cfg.paths
                .iter()
                .map(|p| expand(&self.home, p).display().to_string()),
        );
        Step::new("Back up", a)
    }

    /// Retention; `None` when every keep_* is 0 (keep everything).
    pub fn forget(&self, cfg: &BackupConfig) -> Option<Step> {
        if cfg.keep_daily == 0 && cfg.keep_weekly == 0 && cfg.keep_monthly == 0 {
            return None;
        }
        let mut a = self.base("forget");
        a.extend([format!("--tag={TAG}"), "--prune".into()]);
        for (k, n) in [
            ("daily", cfg.keep_daily),
            ("weekly", cfg.keep_weekly),
            ("monthly", cfg.keep_monthly),
        ] {
            if n > 0 {
                a.push(format!("--keep-{k}={n}"));
            }
        }
        Some(Step::new(
            "Remove snapshots outside the retention policy",
            a,
        ))
    }

    pub fn snapshots(&self) -> Step {
        let mut a = self.base("snapshots");
        a.extend(["--json".into(), format!("--tag={TAG}")]);
        Step::new("List backups", a)
    }

    pub fn check(&self) -> Step {
        Step::new("Verify the repository", self.base("check"))
    }

    /// Restore `snapshot` into `target` (a new or empty directory; never in
    /// place), optionally only `include` paths.
    pub fn restore(&self, snapshot: &str, target: &Path, include: &[String]) -> Result<Step> {
        if !valid_snapshot_id(snapshot) {
            bail!("invalid snapshot id {snapshot:?} (see `rot backup list`)");
        }
        if !target.is_absolute() {
            bail!("the restore target must be an absolute path");
        }
        if let Ok(mut rd) = std::fs::read_dir(target)
            && rd.next().is_some()
        {
            bail!(
                "{} is not empty; restore into a new or empty directory",
                target.display()
            );
        } else if target.exists() && !target.is_dir() {
            bail!("{} exists and is not a directory", target.display());
        }
        let mut a = self.base("restore");
        a.push(format!("--target={}", target.display()));
        for i in include {
            if !i.starts_with('/') {
                bail!(
                    "--include paths are absolute paths inside the backup, e.g. /home/me/Documents"
                );
            }
            a.push(format!("--include={i}"));
        }
        a.extend(["--".into(), snapshot.into()]);
        Ok(Step::new("Restore files", a))
    }
}

/// `latest` or a hexadecimal snapshot id (short or full).
pub fn valid_snapshot_id(s: &str) -> bool {
    s == "latest" || ((8..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct BackupSnapshot {
    pub short_id: String,
    pub id: String,
    /// RFC 3339.
    pub time: String,
    pub hostname: String,
    pub paths: Vec<String>,
    pub tags: Vec<String>,
    pub summary: Option<Summary>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Summary {
    pub total_files_processed: u64,
    pub total_bytes_processed: u64,
    pub data_added: u64,
}

/// Parse `restic snapshots --json`.
pub fn parse_snapshots(json: &str) -> Result<Vec<BackupSnapshot>> {
    let v: Vec<BackupSnapshot> =
        serde_json::from_str(json.trim()).context("parsing restic output")?;
    Ok(v)
}

/// Create a new random repository password file (0600) at `path`. Refuses
/// to replace an existing one: losing it makes the backups unreadable.
pub fn create_password_file(path: &Path) -> Result<()> {
    use std::io::Read;
    if path.exists() {
        bail!(
            "{} already exists; it is the key to existing backups and is never replaced",
            path.display()
        );
    }
    let mut raw = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .context("reading /dev/urandom")?;
    let mut text: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    text.push('\n');
    rot_sys::fsutil::atomic_write(path, text.as_bytes(), 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> BackupConfig {
        BackupConfig {
            repository: Some("/mnt/disk/rot".into()),
            ..BackupConfig::default()
        }
    }

    #[test]
    fn defaults_are_valid_and_need_a_repository() {
        assert!(BackupConfig::default().problems().is_empty());
        assert!(BackupConfig::default().repository().is_err());
        let bad = BackupConfig {
            repository: Some("--x".into()),
            paths: vec!["relative".into()],
            exclude: vec!["-x".into()],
            password_file: "pw".into(),
            ..BackupConfig::default()
        };
        let keys: Vec<String> = bad.problems().into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["repository", "password_file", "paths", "exclude"]);
    }

    #[test]
    fn argv_shapes() {
        let home = Path::new("/home/me");
        let r = Restic::new(&cfg(), home).unwrap();
        let b = r.backup(&cfg()).argv;
        assert_eq!(b[0], "restic");
        assert_eq!(b[1], "--repo=/mnt/disk/rot");
        assert_eq!(b[2], "--password-file=/home/me/.config/rot/backup-password");
        assert!(b.contains(&"--exclude=/home/me/.cache".to_string()));
        assert_eq!(&b[b.len() - 2..], ["--", "/home/me"]);
        let f = r.forget(&cfg()).unwrap().argv;
        assert!(
            f.contains(&"--keep-monthly=12".to_string()) && f.contains(&"--tag=rot".to_string())
        );
        let none = BackupConfig {
            keep_daily: 0,
            keep_weekly: 0,
            keep_monthly: 0,
            ..cfg()
        };
        assert!(r.forget(&none).is_none());
        let t = std::env::temp_dir().join(format!("rot-restore-{}", std::process::id()));
        let s = r
            .restore("latest", &t, &["/home/me/Documents".into()])
            .unwrap();
        assert_eq!(&s.argv[s.argv.len() - 2..], ["--", "latest"]);
        assert!(r.restore("../x", &t, &[]).is_err());
        assert!(r.restore("latest", Path::new("rel"), &[]).is_err());
        assert!(r.restore("latest", &t, &["Documents".into()]).is_err());
        assert!(
            r.restore("latest", Path::new("/"), &[]).is_err(),
            "not empty"
        );
    }

    #[test]
    fn snapshot_json() {
        let j = r#"[{"time":"2026-12-09T10:00:00.123+01:00","tree":"x","paths":["/home/me"],"hostname":"h","username":"me","tags":["rot"],"id":"0123456789abcdef","short_id":"01234567","summary":{"total_files_processed":10,"total_bytes_processed":2048,"data_added":5}}]"#;
        let s = parse_snapshots(j).unwrap();
        assert_eq!(s[0].short_id, "01234567");
        assert_eq!(s[0].summary.as_ref().unwrap().total_bytes_processed, 2048);
        assert!(parse_snapshots("null").is_err() || parse_snapshots("null").unwrap().is_empty());
        assert!(parse_snapshots("[").is_err());
        assert!(valid_snapshot_id("01234567") && !valid_snapshot_id("0123"));
    }

    #[test]
    fn password_file_is_private_and_never_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("rot-pw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("pw");
        create_password_file(&p).unwrap();
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            rot_sys::fsutil::read_capped(&p, 1 << 10)
                .unwrap()
                .trim()
                .len(),
            64
        );
        assert!(create_password_file(&p).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
