//! btrfs snapshots through snapper: create, delete, compare.
//!
//! snapper owns the snapshots, their numbering, cleanup algorithms and the
//! pre/post pairs snap-pac makes around every pacman transaction; Rot only
//! builds its argument vectors and parses its JSON. snapper needs root for
//! the root configuration (/.snapshots is 0750), so every operation is a
//! [`Step`] that elevates when the caller is not root.
//!
//! Listing and rolling the system back belong to `rot_storage::snapshot`: they
//! read the snapshot directory itself (also from the live medium, without
//! snapper) and know the subvolume layout and boot entries.

use anyhow::{Result, bail};
use serde::Serialize;

use crate::step::Step;

pub const DEFAULT_CONFIG: &str = "root";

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

/// `snapper -c CONFIG delete N…`; `existing` are the snapshot numbers there
/// are (`rot_storage::snapshot::list`).
pub fn delete_step(config: &str, numbers: &[u32], existing: &[u32]) -> Result<Step> {
    if numbers.is_empty() {
        bail!("give at least one snapshot number");
    }
    for n in numbers {
        if !existing.contains(n) {
            bail!("there is no snapshot {n} (see `rot snapshot list`)");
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

    #[test]
    fn steps_are_safe() {
        assert!(create_step("-x", "d").is_err());
        let c = create_step("root", "before update").unwrap();
        assert!(c.root);
        assert_eq!(c.argv.last().map(String::as_str), Some("before update"));
        assert!(create_step("root", "two\nlines").is_err());
        assert!(
            delete_step("root", &[9], &[1, 2]).is_err(),
            "missing snapshot"
        );
        assert!(delete_step("root", &[], &[1, 2]).is_err());
        assert_eq!(
            delete_step("root", &[2, 3], &[1, 2, 3]).unwrap().argv,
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
