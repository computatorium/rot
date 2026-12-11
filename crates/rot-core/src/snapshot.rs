use anyhow::{Result, bail};
use serde::Serialize;

use crate::step::Step;

pub const DEFAULT_CONFIG: &str = "root";

pub fn valid_config(c: &str) -> bool {
    !c.is_empty()
        && c.len() <= 64
        && c.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !c.starts_with(['-', '.'])
}

fn base(config: &str) -> Result<Vec<String>> {
    if !valid_config(config) {
        bail!("invalid snapper configuration name {config:?}");
    }
    Ok(vec!["snapper".into(), "-c".into(), config.into()])
}

fn create(
    config: &str,
    description: &str,
    cleanup: Option<&str>,
    userdata: Option<&str>,
) -> Result<Vec<String>> {
    if description.chars().any(char::is_control) || description.len() > 200 {
        bail!("the description must be one line of at most 200 bytes");
    }
    let mut a = base(config)?;
    a.extend([
        "create".into(),
        "--type".into(),
        "single".into(),
        "--print-number".into(),
        "--description".into(),
        description.into(),
    ]);
    if let Some(c) = cleanup {
        a.extend(["--cleanup-algorithm".into(), c.into()]);
    }
    if let Some(u) = userdata {
        if u.chars().any(|c| c.is_control() || c.is_whitespace()) {
            bail!("snapshot userdata must be KEY=VALUE pairs without spaces");
        }
        a.extend(["--userdata".into(), u.into()]);
    }
    Ok(a)
}

pub fn create_step(config: &str, description: &str) -> Result<Step> {
    Ok(Step::new(
        "Create a snapshot",
        create(config, description, Some("number"), None)?,
    )
    .root())
}

pub fn pre_update_argv(config: &str) -> Result<Vec<String>> {
    create(
        config,
        "before the system update (rot)",
        Some("number"),
        Some("important=yes"),
    )
}

pub fn known_good_step(config: &str, userdata: &str) -> Result<Step> {
    Ok(Step::new(
        "Snapshot this boot as the last known-good state",
        create(config, "last known-good boot (rot)", None, Some(userdata))?,
    )
    .root())
}

pub fn delete_step(
    config: &str,
    numbers: &[u32],
    existing: &[u32],
    known_good: Option<u32>,
) -> Result<Step> {
    if numbers.is_empty() {
        bail!("give at least one snapshot number");
    }
    for n in numbers {
        if !existing.contains(n) {
            bail!("there is no snapshot {n} (see `rot snapshot list`)");
        }
        if known_good == Some(*n) {
            bail!(
                "snapshot {n} is the last known-good state that the boot menu offers; it is replaced after the next good boot"
            );
        }
    }
    let mut a = base(config)?;
    a.push("delete".into());
    a.extend(numbers.iter().map(u32::to_string));
    Ok(Step::new("Delete snapshots", a).root())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    pub kind: char,
    pub flags: String,
    pub path: String,
}

pub fn status_step(config: &str, from: u32, to: u32) -> Result<Step> {
    let mut a = base(config)?;
    a.extend(["status".into(), format!("{from}..{to}")]);
    Ok(Step::new("Compare snapshots", a).root())
}

pub fn diff_step(config: &str, from: u32, to: u32, path: &str) -> Result<Step> {
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        bail!("give an absolute path, e.g. /etc/pacman.conf");
    }
    let mut a = base(config)?;
    a.extend(["diff".into(), format!("{from}..{to}"), path.into()]);
    Ok(Step::new("Show file differences", a).root())
}

pub fn parse_status(out: &str) -> Vec<Change> {
    out.lines()
        .filter_map(|l| {
            let (flags, path) = l.split_once(' ')?;
            if flags.chars().count() < 2 || !path.starts_with('/') {
                return None;
            }
            Some(Change {
                kind: flags.chars().next()?,
                flags: flags.to_string(),
                path: path.to_string(),
            })
        })
        .collect()
}
