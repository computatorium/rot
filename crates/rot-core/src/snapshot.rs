//! btrfs snapshots through snapper: list, create, delete, compare.
//!
//! snapper owns the snapshots, their numbering, cleanup algorithms and the
//! pre/post pairs snap-pac makes around every pacman transaction; Rot only
//! builds its argument vectors and parses its JSON. snapper needs root for
//! the root configuration (/.snapshots is 0750), so every operation is a
//! [`Step`] that elevates when the caller is not root.
//!
//! Rolling the whole system back is not done here: that belongs to the
//! installation lifecycle (it must know the subvolume layout the installer
//! created and the boot entries that point at it).

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::step::Step;

pub const DEFAULT_CONFIG: &str = "root";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub number: u32,
    /// `single`, `pre` or `post`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "pre-number", skip_serializing_if = "Option::is_none")]
    pub pre_number: Option<u32>,
    /// `YYYY-MM-DD HH:MM:SS` local time as snapper prints it.
    pub date: String,
    pub user: String,
    pub cleanup: String,
    pub description: String,
    /// Snapshot the system boots by default (btrfs default subvolume).
    pub default: bool,
    /// Snapshot the system runs from now.
    pub active: bool,
    #[serde(rename = "used-space", skip_serializing_if = "Option::is_none")]
    pub used_space: Option<u64>,
}

/// Validate a snapper configuration name (an argument, never an option).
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

/// `snapper --jsonout -c CONFIG list`.
pub fn list_step(config: &str) -> Result<Step> {
    let mut a = base(config)?;
    a.insert(1, "--jsonout".into());
    a.extend(["list".into(), "--disable-used-space".into()]);
    Ok(Step::new("List snapshots", a).root())
}

/// Parse `snapper --jsonout list` (`{"root": [ … ]}`), dropping the
/// "current" pseudo-snapshot 0.
pub fn parse_list(json: &str, config: &str) -> Result<Vec<Snapshot>> {
    let v: serde_json::Value = serde_json::from_str(json)?;
    let arr = v
        .get(config)
        .cloned()
        .unwrap_or(serde_json::Value::Array(vec![]));
    let mut s: Vec<Snapshot> = serde_json::from_value(arr)?;
    s.retain(|x| x.number != 0);
    Ok(s)
}

/// `snapper -c CONFIG create` with a description; cleanup by number so
/// snapper-cleanup.timer limits how many accumulate.
pub fn create_step(config: &str, description: &str) -> Result<Step> {
    if description.chars().any(char::is_control) || description.len() > 200 {
        bail!("the description must be one line of at most 200 bytes");
    }
    let mut a = base(config)?;
    a.extend([
        "create".into(),
        "--type".into(),
        "single".into(),
        "--cleanup-algorithm".into(),
        "number".into(),
        "--print-number".into(),
        "--description".into(),
        description.into(),
    ]);
    Ok(Step::new("Create a snapshot", a).root())
}

/// `snapper -c CONFIG delete N…`, refusing the snapshot the system runs
/// from or boots by default.
pub fn delete_step(config: &str, numbers: &[u32], existing: &[Snapshot]) -> Result<Step> {
    if numbers.is_empty() {
        bail!("give at least one snapshot number");
    }
    for n in numbers {
        let Some(s) = existing.iter().find(|s| s.number == *n) else {
            bail!("there is no snapshot {n} (see `rot snapshot list`)");
        };
        if s.active || s.default {
            bail!(
                "snapshot {n} is the one the system {} from; it cannot be deleted",
                if s.active { "runs" } else { "boots" }
            );
        }
    }
    let mut a = base(config)?;
    a.push("delete".into());
    a.extend(numbers.iter().map(u32::to_string));
    Ok(Step::new("Delete snapshots", a).root())
}

/// One changed path between two snapshots (`snapper status`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    /// `+` created, `-` deleted, `c` content, `t` type, or `.` with
    /// permission/owner/xattr/ACL flags in `flags`.
    pub kind: char,
    pub flags: String,
    pub path: String,
}

/// `snapper -c CONFIG status A..B` (`0` is the running system).
pub fn status_step(config: &str, from: u32, to: u32) -> Result<Step> {
    let mut a = base(config)?;
    a.extend(["status".into(), format!("{from}..{to}")]);
    Ok(Step::new("Compare snapshots", a).root())
}

/// `snapper -c CONFIG diff A..B PATH`: unified diff of one file.
pub fn diff_step(config: &str, from: u32, to: u32, path: &str) -> Result<Step> {
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        bail!("give an absolute path, e.g. /etc/pacman.conf");
    }
    let mut a = base(config)?;
    a.extend(["diff".into(), format!("{from}..{to}"), path.into()]);
    Ok(Step::new("Show file differences", a).root())
}

/// Parse `snapper status` lines: six flag columns, a space, the path.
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

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"root":[
      {"subvolume":"/","number":0,"default":false,"active":false,"type":"single","pre-number":null,"date":"","user":"root","used-space":null,"cleanup":"","description":"current","userdata":null},
      {"subvolume":"/","number":1,"default":true,"active":true,"type":"single","pre-number":null,"date":"2026-12-09 10:00:00","user":"root","cleanup":"","description":"first root filesystem","userdata":null},
      {"subvolume":"/","number":2,"default":false,"active":false,"type":"pre","date":"2026-12-09 11:00:00","user":"root","cleanup":"number","description":"pacman -S vim","userdata":{"important":"no"}},
      {"subvolume":"/","number":3,"default":false,"active":false,"type":"post","pre-number":2,"date":"2026-12-09 11:00:05","user":"root","cleanup":"number","description":"vim","userdata":null}
    ]}"#;

    #[test]
    fn list_parses_and_drops_current() {
        let s = parse_list(LIST, "root").unwrap();
        assert_eq!(s.len(), 3);
        assert!(s[0].active && s[0].default);
        assert_eq!(s[2].kind, "post");
        assert_eq!(s[2].pre_number, Some(2));
        assert!(parse_list(LIST, "home").unwrap().is_empty());
        assert!(parse_list("nope", "root").is_err());
    }

    #[test]
    fn steps_are_safe() {
        assert!(list_step("-x").is_err());
        assert!(list_step("root").unwrap().root);
        let c = create_step("root", "before update").unwrap();
        assert_eq!(c.argv.last().map(String::as_str), Some("before update"));
        assert!(create_step("root", "two\nlines").is_err());
        let s = parse_list(LIST, "root").unwrap();
        assert!(delete_step("root", &[1], &s).is_err(), "active snapshot");
        assert!(delete_step("root", &[9], &s).is_err(), "missing snapshot");
        assert!(delete_step("root", &[], &s).is_err());
        assert_eq!(
            delete_step("root", &[2, 3], &s).unwrap().argv,
            ["snapper", "-c", "root", "delete", "2", "3"]
        );
        assert_eq!(status_step("root", 2, 0).unwrap().argv[4], "2..0");
        assert!(diff_step("root", 2, 3, "etc/x").is_err());
    }

    #[test]
    fn status_lines() {
        let c =
            parse_status("c..... /etc/pacman.conf\n+..... /usr/bin/vim\n.p.... /etc/x y\nbad\n");
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].kind, 'c');
        assert_eq!(c[2].path, "/etc/x y");
        assert_eq!(c[2].flags, ".p....");
    }
}
