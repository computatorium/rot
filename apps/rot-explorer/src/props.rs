//! The rows of the Properties dialog.

use std::ffi::CStr;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::mime::MimeDb;
use crate::ops::Totals;
use rot_core::fmt;

/// `rwxr-xr-x`, with setuid/setgid/sticky as `s`/`S`/`t`/`T`.
pub fn mode_string(mode: u32) -> String {
    let bit = |m: u32, c: char| if mode & m != 0 { c } else { '-' };
    let special = |m: u32, x: u32, lower: char, upper: char| match (mode & m != 0, mode & x != 0) {
        (true, true) => lower,
        (true, false) => upper,
        (false, true) => 'x',
        (false, false) => '-',
    };
    [
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        special(0o4000, 0o100, 's', 'S'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        special(0o2000, 0o010, 's', 'S'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        special(0o1000, 0o001, 't', 'T'),
    ]
    .iter()
    .collect()
}

pub fn user_name(uid: u32) -> String {
    // SAFETY: getpwuid returns null or a pointer to static storage that is
    // copied immediately; only the UI thread calls it.
    unsafe {
        let p = libc::getpwuid(uid);
        if p.is_null() {
            return uid.to_string();
        }
        CStr::from_ptr((*p).pw_name).to_string_lossy().into_owned()
    }
}

pub fn group_name(gid: u32) -> String {
    // SAFETY: as for `user_name`.
    unsafe {
        let p = libc::getgrgid(gid);
        if p.is_null() {
            return gid.to_string();
        }
        CStr::from_ptr((*p).gr_name).to_string_lossy().into_owned()
    }
}

fn count_line(t: &Totals) -> String {
    // The folder itself is not counted among its folders.
    let mut s = format!(
        "{}, {}",
        fmt::count(t.files as usize, "file", "files"),
        fmt::count(t.folders.saturating_sub(1) as usize, "folder", "folders")
    );
    if t.unreadable > 0 {
        s.push_str(&format!(" ({} unreadable)", t.unreadable));
    }
    s
}

fn size_line(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else {
        format!("{} ({bytes} bytes)", fmt::bytes(bytes))
    }
}

/// One item. `totals` is the recursive size for a folder (`None` while it
/// is being computed).
pub fn rows(path: &Path, db: &MimeDb, totals: Option<&Totals>) -> Vec<(String, String)> {
    let mut r = Vec::new();
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    r.push(("Name".to_string(), name));
    if let Some(p) = path.parent() {
        r.push(("Location".into(), p.display().to_string()));
    }
    let Ok(lm) = std::fs::symlink_metadata(path) else {
        r.push(("Status".into(), "It no longer exists.".into()));
        return r;
    };
    if lm.file_type().is_symlink() {
        let target = std::fs::read_link(path).unwrap_or_default();
        r.push(("Link to".into(), target.display().to_string()));
    }
    let m = std::fs::metadata(path).unwrap_or_else(|_| lm.clone());
    let is_dir = m.is_dir();
    let mime = db.type_of_path(path, is_dir);
    r.push(("Type".into(), format!("{} ({mime})", db.describe(&mime))));
    if is_dir {
        match totals {
            Some(t) => {
                r.push(("Size".into(), size_line(t.bytes)));
                r.push(("Contents".into(), count_line(t)));
            }
            None => {
                r.push(("Size".into(), "Calculating…".into()));
                r.push(("Contents".into(), "Calculating…".into()));
            }
        }
    } else {
        r.push(("Size".into(), size_line(m.len())));
    }
    r.push(("Modified".into(), fmt::datetime(m.mtime())));
    r.push(("Accessed".into(), fmt::datetime(m.atime())));
    let mode = m.permissions().mode();
    r.push((
        "Permissions".into(),
        format!("{} ({:04o})", mode_string(mode), mode & 0o7777),
    ));
    r.push(("Owner".into(), user_name(m.uid())));
    r.push(("Group".into(), group_name(m.gid())));
    r
}

/// Several items: how many and their combined size.
pub fn rows_many(paths: &[PathBuf], totals: Option<&Totals>) -> Vec<(String, String)> {
    let mut r = vec![(
        "Selected".to_string(),
        fmt::count(paths.len(), "item", "items"),
    )];
    if let Some(p) = paths.first().and_then(|p| p.parent()) {
        r.push(("Location".into(), p.display().to_string()));
    }
    match totals {
        Some(t) => {
            r.push(("Size".into(), size_line(t.bytes)));
            r.push(("Contents".into(), count_line(t)));
        }
        None => r.push(("Size".into(), "Calculating…".into())),
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::testutil::Tmp;

    #[test]
    fn permissions_read_like_ls() {
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
        assert_eq!(mode_string(0o4755), "rwsr-xr-x");
        assert_eq!(mode_string(0o4644), "rwSr--r--");
        assert_eq!(mode_string(0o1777), "rwxrwxrwt");
        assert_eq!(mode_string(0o1776), "rwxrwxrwT");
    }

    #[test]
    fn a_file_and_a_folder_describe_themselves() {
        let t = Tmp::new();
        let f = t.file("d/note.txt", "hello");
        let db = MimeDb::from_globs("50:text/plain:*.txt\n");
        let r = rows(&f, &db, None);
        let get = |k: &str| r.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
        assert_eq!(get("Name").as_deref(), Some("note.txt"));
        assert_eq!(get("Size").as_deref(), Some("5 bytes"));
        assert!(get("Type").unwrap().contains("text/plain"));
        assert!(get("Permissions").unwrap().starts_with("rw"));
        let d = rows(&t.path().join("d"), &db, None);
        assert!(
            d.iter()
                .any(|(k, v)| k == "Size" && v.contains("Calculating"))
        );
        let tot = Totals {
            files: 1,
            folders: 1,
            bytes: 5,
            unreadable: 0,
        };
        let d = rows(&t.path().join("d"), &db, Some(&tot));
        assert!(
            d.iter()
                .any(|(k, v)| k == "Contents" && v == "1 file, 0 folders")
        );
    }
}
