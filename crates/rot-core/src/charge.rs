use std::path::{Path, PathBuf};

use rot_sys::fsutil;

pub const STATE: &str = "/etc/rot/charge-limit";
pub const MIN: u8 = 20;
pub const MAX: u8 = 100;

const SUPPLY: &str = "/sys/class/power_supply";
const ATTR: &str = "charge_control_end_threshold";

pub fn supported() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(SUPPLY)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join(ATTR))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found
}

pub fn current() -> Option<u8> {
    supported()
        .first()
        .and_then(fsutil::read_attr)
        .and_then(|t| t.parse().ok())
}

pub fn check(limit: u8) -> Result<u8, String> {
    if (MIN..=MAX).contains(&limit) {
        Ok(limit)
    } else {
        Err(format!(
            "the charge limit is between {MIN} and {MAX} percent"
        ))
    }
}

pub fn apply(limit: u8) -> Result<(), String> {
    let limit = check(limit)?;
    let batteries = supported();
    if batteries.is_empty() {
        return Err("this computer's battery does not support a charge limit".into());
    }
    for p in &batteries {
        fsutil::write_attr(p, &limit.to_string()).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    fsutil::atomic_write(Path::new(STATE), format!("{limit}\n").as_bytes(), 0o644)
        .map_err(|e| format!("{STATE}: {e:#}"))
}

pub fn restore() -> Result<(), String> {
    let saved = fsutil::read_opt(Path::new(STATE)).map_err(|e| format!("{STATE}: {e:#}"))?;
    match saved.and_then(|t| t.trim().parse().ok()) {
        Some(limit) if !supported().is_empty() => apply(limit),
        _ => Ok(()),
    }
}

pub fn request(limit: u8) -> Result<(), String> {
    let limit = check(limit)?;
    if current().is_none_or(|c| c == limit) {
        return Ok(());
    }
    crate::helper::run(&["charge-limit", &limit.to_string()], None).map(|_| ())
}
