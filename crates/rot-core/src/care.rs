use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::pacman::{self, Recorded};
use crate::service::{self, Manager};
use crate::{fmt, health};

pub const SMART_LOG: &str = "/var/lib/rot/smart.json";

const SMART_KEEP: usize = 20;
const SMART_RECENT_SECS: i64 = 90 * 86400;
const UPDATES_COOLDOWN_SECS: i64 = 3 * 86400;
const GIB: u64 = 1 << 30;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct CareConfig {
    pub updates: bool,
    pub reboot: bool,
    pub backup: bool,
    pub health: bool,
    pub space: bool,
    pub space_min_gib: u32,
}

impl Default for CareConfig {
    fn default() -> Self {
        CareConfig {
            updates: true,
            reboot: true,
            backup: true,
            health: true,
            space: true,
            space_min_gib: 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Software,
    Files,
    Backup,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub key: String,
    pub fingerprint: String,
    pub summary: String,
    pub body: String,
    pub icon: &'static str,
    pub critical: bool,
    pub cooldown: i64,
    pub open: Option<(Open, &'static str)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Seen {
    fingerprint: String,
    at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct State(BTreeMap<String, Seen>);

impl State {
    pub fn path() -> Result<PathBuf> {
        Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/care.json"))
    }

    pub fn load(path: &Path) -> State {
        rot_sys::fsutil::read_opt(path)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        rot_sys::fsutil::atomic_write(path, &serde_json::to_vec(self)?, 0o644)
    }

    pub fn due<'a>(&mut self, alerts: &'a [Alert], now: i64) -> Vec<&'a Alert> {
        self.0.retain(|k, _| alerts.iter().any(|a| &a.key == k));
        let mut show = Vec::new();
        for a in alerts {
            let fresh = match self.0.get(&a.key) {
                None => true,
                Some(s) => s.fingerprint != a.fingerprint && now - s.at >= a.cooldown,
            };
            if fresh {
                self.0.insert(
                    a.key.clone(),
                    Seen {
                        fingerprint: a.fingerprint.clone(),
                        at: now,
                    },
                );
                show.push(a);
            }
        }
        show
    }
}

fn digest(parts: impl IntoIterator<Item = impl Hash>) -> String {
    let mut h = DefaultHasher::new();
    parts.into_iter().for_each(|p| p.hash(&mut h));
    format!("{:x}", h.finish())
}

pub fn metered() -> bool {
    rot_sys::process::run_tool("nmcli", &["-t", "-f", "GENERAL.METERED", "device", "show"])
        .is_ok_and(|out| out.lines().any(|l| l.starts_with("GENERAL.METERED:yes")))
}

fn updates() -> Option<Alert> {
    let r = Recorded::load(Path::new(pacman::UPDATES_STATE)).ok()??;
    let n = r.updates.len();
    (n > 0).then(|| Alert {
        key: "updates".into(),
        fingerprint: digest(r.updates.iter().map(|u| (&u.name, &u.to))),
        summary: format!("{} available", fmt::count(n, "update", "updates")),
        body: "Open Software to review and install them.".into(),
        icon: "software-update-available",
        critical: false,
        cooldown: UPDATES_COOLDOWN_SECS,
        open: Some((Open::Software, "Open Software")),
    })
}

fn major(version: &str) -> Option<u64> {
    let digits: String = version
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

fn reboot_reason() -> Option<String> {
    if let Some(k) = health::kernel_replaced() {
        return Some(format!("The kernel was updated since {k} started."));
    }
    let running = rot_sys::process::run_tool("systemctl", &["show", "-p", "Version", "--value"])
        .ok()
        .and_then(|v| major(&v))?;
    let installed = pacman::query(&["-Q", "systemd"])
        .ok()
        .and_then(|v| major(v.split_whitespace().nth(1)?))?;
    (running != installed).then(|| format!("systemd was updated from version {running}."))
}

fn reboot() -> Option<Alert> {
    let why = reboot_reason()?;
    Some(Alert {
        key: "reboot".into(),
        fingerprint: digest([&why]),
        summary: "Restart to finish updating".into(),
        body: why,
        icon: "system-reboot-symbolic",
        critical: false,
        cooldown: 0,
        open: None,
    })
}

fn failure(key: &str, summary: &str, body: &str, open: Option<(Open, &'static str)>) -> Alert {
    Alert {
        key: format!("failed:{key}"),
        fingerprint: String::new(),
        summary: summary.into(),
        body: body.into(),
        icon: "dialog-warning",
        critical: true,
        cooldown: 0,
        open,
    }
}

fn failed_units(cfg: &CareConfig) -> Vec<Alert> {
    let mut v = Vec::new();
    if cfg.backup {
        let user = service::failed(Manager::User);
        if user.iter().any(|u| u == "rot-backup.service") {
            v.push(failure(
                "backup",
                "The last backup failed",
                "Your files were not backed up. Open Backup settings to see why.",
                Some((Open::Backup, "Open backup")),
            ));
        }
    }
    if cfg.backup || cfg.health {
        let system = service::failed(Manager::System);
        let any = |p: &dyn Fn(&str) -> bool| system.iter().any(|u| p(u));
        if cfg.backup && any(&|u| u.starts_with("snapper-")) {
            v.push(failure(
                "snapshot",
                "Snapshots are failing",
                "Run `rot logs -u snapper-timeline.service` to see why.",
                None,
            ));
        }
        if cfg.health && any(&|u| u.starts_with("btrfs-scrub@")) {
            v.push(failure(
                "scrub",
                "The disk check found errors",
                "The monthly btrfs scrub failed. Back up your files, then run `rot logs -u btrfs-scrub@-.service`.",
                None,
            ));
        }
    }
    v
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SmartEvent {
    pub device: String,
    pub message: String,
    pub at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
struct SmartLog {
    events: Vec<SmartEvent>,
}

fn read_smart() -> SmartLog {
    rot_sys::fsutil::read_opt(Path::new(SMART_LOG))
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn record_smart(event: SmartEvent) -> Result<()> {
    let path = Path::new(SMART_LOG);
    let mut log = read_smart();
    log.events.push(event);
    let excess = log.events.len().saturating_sub(SMART_KEEP);
    log.events.drain(..excess);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    rot_sys::fsutil::atomic_write(path, &serde_json::to_vec(&log)?, 0o644)
}

fn smart(now: i64) -> Vec<Alert> {
    let mut latest: BTreeMap<String, SmartEvent> = BTreeMap::new();
    for e in read_smart()
        .events
        .into_iter()
        .filter(|e| now - e.at < SMART_RECENT_SECS)
    {
        latest.insert(e.device.clone(), e);
    }
    latest
        .into_values()
        .map(|e| Alert {
            key: format!("smart:{}", e.device),
            fingerprint: e.at.to_string(),
            summary: format!("Disk {} may be failing", e.device),
            body: format!("{} Back up your files soon.", e.message),
            icon: "drive-harddisk",
            critical: true,
            cooldown: 0,
            open: None,
        })
        .collect()
}

fn space(min_gib: u32) -> Vec<Alert> {
    let mut seen = Vec::new();
    let mut paths = vec![PathBuf::from("/")];
    paths.extend(rot_sys::fsutil::home());
    let mut out = Vec::new();
    for p in paths {
        let Ok(dev) = std::fs::metadata(&p).map(|m| m.dev()) else {
            continue;
        };
        if seen.contains(&dev) {
            continue;
        }
        seen.push(dev);
        let Ok(free) = rot_sys::fsutil::free_bytes(&p) else {
            continue;
        };
        if free < u64::from(min_gib) * GIB {
            out.push(Alert {
                key: format!("space:{}", p.display()),
                fingerprint: String::new(),
                summary: "Low disk space".into(),
                body: format!(
                    "Only {} is free on {}. Delete files you no longer need.",
                    fmt::bytes(free),
                    p.display()
                ),
                icon: "drive-harddisk",
                critical: free < GIB,
                cooldown: 0,
                open: Some((Open::Files, "Open files")),
            });
        }
    }
    out
}

pub fn collect(cfg: &CareConfig, now: i64) -> Vec<Alert> {
    let mut v = Vec::new();
    if cfg.updates {
        v.extend(updates());
    }
    if cfg.reboot {
        v.extend(reboot());
    }
    v.extend(failed_units(cfg));
    if cfg.health {
        v.extend(smart(now));
    }
    if cfg.space && cfg.space_min_gib > 0 {
        v.extend(space(cfg.space_min_gib));
    }
    v
}
