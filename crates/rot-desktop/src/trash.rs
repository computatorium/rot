//! The freedesktop.org Trash specification: `files/` and `info/` under
//! `$XDG_DATA_HOME/Trash`, or on other filesystems `$topdir/.Trash/$uid`
//! (when the administrator made `.Trash` a sticky, non-link directory) or
//! `$topdir/.Trash-$uid`. Paths in a `.trashinfo` are percent-encoded and,
//! for a trash at a top directory, relative to it.
//!
//! This module only knows the layout and the file format; moving files is
//! the caller's (Explorer's `ops`). Shared by every application that trashes
//! files (Explorer, Image, Calculate, Fonts). The `directorysizes` cache of
//! the specification is not written.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rot_core::uri::{percent_decode_path, percent_encode_bytes};

/// A trash directory and the top directory its paths are relative to
/// (`None` for the home trash: absolute paths).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashDir {
    pub root: PathBuf,
    pub topdir: Option<PathBuf>,
}

impl TrashDir {
    pub fn files(&self) -> PathBuf {
        self.root.join("files")
    }
    pub fn info(&self) -> PathBuf {
        self.root.join("info")
    }
}

pub fn home_trash(data_home: &Path) -> TrashDir {
    TrashDir {
        root: data_home.join("Trash"),
        topdir: None,
    }
}

fn make_private_dir(p: &Path) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && p.is_dir() => Ok(()),
        Err(e) => Err(e),
    }
}

/// Create `files/` and `info/` (and the trash directory) if needed.
pub fn ensure(t: &TrashDir) -> io::Result<()> {
    if let Some(parent) = t.root.parent() {
        std::fs::create_dir_all(parent)?;
    }
    make_private_dir(&t.root)?;
    make_private_dir(&t.files())?;
    make_private_dir(&t.info())
}

/// The mount's top directory for `path`: the highest ancestor on the same
/// device.
pub fn topdir_of(path: &Path) -> io::Result<PathBuf> {
    let dev = std::fs::symlink_metadata(path)?.dev();
    let parent = path.parent().unwrap_or(Path::new("/"));
    let mut top = std::fs::canonicalize(parent)?;
    while let Some(up) = top.parent() {
        match std::fs::metadata(up) {
            Ok(m) if m.dev() == dev => top = up.to_path_buf(),
            _ => break,
        }
    }
    Ok(top)
}

/// `$topdir/.Trash/$uid` if `.Trash` qualifies, else `$topdir/.Trash-$uid`.
pub fn topdir_trash(topdir: &Path, uid: u32) -> TrashDir {
    let shared = topdir.join(".Trash");
    let usable = std::fs::symlink_metadata(&shared)
        .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink() && m.mode() & libc::S_ISVTX != 0);
    let root = if usable {
        shared.join(uid.to_string())
    } else {
        topdir.join(format!(".Trash-{uid}"))
    };
    TrashDir {
        root,
        topdir: Some(topdir.to_path_buf()),
    }
}

/// Where `path` goes: the home trash when it is on the home trash's
/// filesystem, else the trash at its top directory. The directory is
/// created. `Err` when no trash can be made there (read-only medium…): the
/// caller falls back to the home trash with a copy.
pub fn trash_for(path: &Path, home: &TrashDir, uid: u32) -> io::Result<TrashDir> {
    ensure(home)?;
    let dev = std::fs::symlink_metadata(path)?.dev();
    if std::fs::metadata(&home.root)?.dev() == dev {
        return Ok(home.clone());
    }
    let t = topdir_trash(&topdir_of(path)?, uid);
    ensure(&t)?;
    Ok(t)
}

/// Every trash that exists: home plus those at the given mount points.
pub fn roots(home: &TrashDir, mounts: &[PathBuf], uid: u32) -> Vec<TrashDir> {
    let mut out = vec![home.clone()];
    for m in mounts {
        let t = topdir_trash(m, uid);
        if t.root.join("info").is_dir() && !out.iter().any(|o| o.root == t.root) {
            out.push(t);
        }
    }
    out
}

// ── .trashinfo ──────────────────────────────────────────────────────────

pub fn encode_info(path_value: &Path, deletion_date: &str) -> String {
    format!(
        "[Trash Info]\nPath={}\nDeletionDate={deletion_date}\n",
        percent_encode_bytes(path_value.as_os_str().as_bytes())
    )
}

/// `(Path, DeletionDate)` of a `.trashinfo`, `Path` decoded and not yet
/// made absolute.
pub fn parse_info(text: &str) -> Option<(PathBuf, String)> {
    let mut in_group = false;
    let (mut path, mut date) = (None, String::new());
    for l in text.lines() {
        let l = l.trim_end();
        if l.starts_with('[') {
            in_group = l == "[Trash Info]";
        } else if in_group && let Some(v) = l.strip_prefix("Path=") {
            path.get_or_insert_with(|| percent_decode_path(v));
        } else if in_group && let Some(v) = l.strip_prefix("DeletionDate=") {
            date = v.to_string();
        }
    }
    path.map(|p| (p, date))
}

/// The original location recorded in `.trashinfo` text.
pub fn original_of(t: &TrashDir, info_text: &str) -> Option<(PathBuf, String)> {
    let (p, date) = parse_info(info_text)?;
    let abs = match (&t.topdir, p.is_absolute()) {
        (_, true) => p,
        (Some(top), false) => top.join(p),
        (None, false) => return None,
    };
    Some((abs, date))
}

/// A claimed name in a trash: the `.trashinfo` exists (created
/// exclusively), the file goes to `file`.
#[derive(Debug)]
pub struct Reservation {
    pub file: PathBuf,
    pub info: PathBuf,
}

/// `report.pdf`, `report.2.pdf`, `report.3.pdf`…
pub fn candidate(base: &OsStr, n: u32) -> OsString {
    if n <= 1 {
        return base.to_os_string();
    }
    let b = base.as_bytes();
    let (stem, ext) = match b.iter().rposition(|c| *c == b'.').filter(|i| *i > 0) {
        Some(i) => b.split_at(i),
        None => (b, &b[b.len()..]),
    };
    let mut out = stem.to_vec();
    out.extend_from_slice(format!(".{n}").as_bytes());
    out.extend_from_slice(ext);
    OsString::from_vec(out)
}

/// Claim a free name for `original` in `t` and write its `.trashinfo`.
pub fn reserve(t: &TrashDir, original: &Path, now_iso: &str) -> io::Result<Reservation> {
    let base = original
        .file_name()
        .map_or_else(|| OsString::from("file"), OsStr::to_os_string);
    let recorded = match &t.topdir {
        Some(top) => original.strip_prefix(top).unwrap_or(original),
        None => original,
    };
    let text = encode_info(recorded, now_iso);
    for n in 1..100_000u32 {
        let name = candidate(&base, n);
        let file = t.files().join(&name);
        if std::fs::symlink_metadata(&file).is_ok() {
            continue;
        }
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let info = t.info().join(info_name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&info)
        {
            Ok(mut f) => {
                if let Err(e) = f.write_all(text.as_bytes()) {
                    let _ = std::fs::remove_file(&info);
                    return Err(e);
                }
                return Ok(Reservation { file, info });
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("no free name in the trash"))
}

/// One trashed file as the trash directories record it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The name it had before it was trashed.
    pub name: String,
    /// Where the data is now (`files/<stored name>`).
    pub file: PathBuf,
    /// Where it was before it was trashed.
    pub original: PathBuf,
    /// `DeletionDate` as written in the `.trashinfo`.
    pub deleted: String,
    /// The `.trashinfo` file.
    pub info: PathBuf,
}

/// The entries of the given trashes (unordered); records without a usable
/// `.trashinfo` or without their data file are skipped.
pub fn entries(dirs: &[TrashDir]) -> Vec<Entry> {
    let mut out = Vec::new();
    for t in dirs {
        let Ok(rd) = std::fs::read_dir(t.info()) else {
            continue;
        };
        for e in rd.flatten() {
            let ip = e.path();
            let Some(stored) = ip
                .file_name()
                .and_then(|n| n.as_bytes().strip_suffix(b".trashinfo"))
                .map(OsStr::from_bytes)
            else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&ip) else {
                continue;
            };
            let Some((original, deleted)) = original_of(t, &text) else {
                continue;
            };
            let file = t.files().join(stored);
            if std::fs::symlink_metadata(&file).is_err() {
                continue;
            }
            let name = original.file_name().map_or_else(
                || stored.to_string_lossy().into_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
            out.push(Entry {
                name,
                file,
                original,
                deleted,
                info: ip,
            });
        }
    }
    out
}

/// Move `path` into the trash that fits it (the home trash on its
/// filesystem, else the trash at its top directory) and record where it
/// came from. `now_iso` is `YYYY-MM-DDThh:mm:ss`, local time. A rename
/// that crosses filesystems is an error: the caller decides about copying.
pub fn trash_path(path: &Path, home: &TrashDir, uid: u32, now_iso: &str) -> io::Result<Entry> {
    let abs = std::fs::canonicalize(path.parent().unwrap_or(Path::new("/")))?.join(
        path.file_name()
            .ok_or_else(|| io::Error::other("no file name"))?,
    );
    let dir = trash_for(&abs, home, uid)?;
    let r = reserve(&dir, &abs, now_iso)?;
    if let Err(e) = std::fs::rename(&abs, &r.file) {
        let _ = std::fs::remove_file(&r.info);
        return Err(e);
    }
    let (original, deleted) = std::fs::read_to_string(&r.info)
        .ok()
        .and_then(|t| original_of(&dir, &t))
        .unwrap_or((abs, now_iso.to_string()));
    Ok(Entry {
        name: original
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        file: r.file,
        original,
        deleted,
        info: r.info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Tmp {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "rot-desktop-trash-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
        fn dir(&self, rel: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(&p).unwrap();
            p
        }
        fn file(&self, rel: &str, content: &str) -> PathBuf {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, content).unwrap();
            p
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn trashinfo_format_encodes_the_path() {
        assert_eq!(
            encode_info(Path::new("/home/me/My Docs/a#b.txt"), "2026-12-09T10:00:00"),
            "[Trash Info]\nPath=/home/me/My%20Docs/a%23b.txt\nDeletionDate=2026-12-09T10:00:00\n"
        );
        let (p, d) = parse_info(
            "[Trash Info]\nPath=/home/me/My%20Docs/a%23b.txt\nDeletionDate=2026-12-09T10:00:00\n",
        )
        .unwrap();
        assert_eq!(p, Path::new("/home/me/My Docs/a#b.txt"));
        assert_eq!(d, "2026-12-09T10:00:00");
        assert!(parse_info("[Other]\nPath=/x\n").is_none());
    }

    #[test]
    fn relative_paths_are_relative_to_the_top_directory() {
        let t = TrashDir {
            root: "/mnt/d/.Trash-1000".into(),
            topdir: Some("/mnt/d".into()),
        };
        let (p, _) = original_of(&t, "[Trash Info]\nPath=sub/a.txt\nDeletionDate=x\n").unwrap();
        assert_eq!(p, Path::new("/mnt/d/sub/a.txt"));
        let home = home_trash(Path::new("/h"));
        assert!(original_of(&home, "[Trash Info]\nPath=rel\n").is_none());
    }

    #[test]
    fn names_collide_into_numbered_candidates() {
        assert_eq!(candidate("a.txt".as_ref(), 1), "a.txt");
        assert_eq!(candidate("a.txt".as_ref(), 2), "a.2.txt");
        assert_eq!(candidate(".bashrc".as_ref(), 2), ".bashrc.2");
        assert_eq!(candidate("noext".as_ref(), 3), "noext.3");
    }

    #[test]
    fn reservations_claim_unique_names_and_list_back() {
        let t = Tmp::new();
        let tr = home_trash(&t.dir("data"));
        ensure(&tr).unwrap();
        let orig = t.file("src/a.txt", "one");
        let r1 = reserve(&tr, &orig, "2026-01-01T00:00:00").unwrap();
        std::fs::rename(&orig, &r1.file).unwrap();
        let orig = t.file("src/a.txt", "two");
        let r2 = reserve(&tr, &orig, "2026-01-02T00:00:00").unwrap();
        std::fs::rename(&orig, &r2.file).unwrap();
        assert!(r1.file.ends_with("files/a.txt"));
        assert!(r2.file.ends_with("files/a.2.txt"));
        assert!(r2.info.ends_with("info/a.2.txt.trashinfo"));
        let mode = std::fs::metadata(&tr.root).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let mut items = entries(std::slice::from_ref(&tr));
        items.sort_by(|a, b| a.deleted.cmp(&b.deleted));
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].name, "a.txt", "shown under the original name");
        assert_eq!(items[1].file, tr.files().join("a.2.txt"));
        assert_eq!(items[1].original, t.path().join("src/a.txt"));
    }

    #[test]
    fn trash_path_moves_the_file_and_records_the_origin() {
        let t = Tmp::new();
        let home = home_trash(&t.dir("data"));
        let f = t.file("docs/report.pdf", "x");
        let e = trash_path(&f, &home, 1000, "2026-12-09T10:00:00").unwrap();
        assert!(!f.exists());
        assert!(e.file.exists());
        assert_eq!(e.name, "report.pdf");
        assert_eq!(e.deleted, "2026-12-09T10:00:00");
        assert_eq!(entries(&[home]).len(), 1);
        assert!(
            trash_path(
                &t.path().join("none"),
                &home_trash(&t.path().join("data")),
                1000,
                "x"
            )
            .is_err()
        );
    }

    #[test]
    fn the_home_trash_is_used_on_the_same_filesystem_and_top_dirs_are_found() {
        let t = Tmp::new();
        let home = home_trash(&t.dir("data"));
        let f = t.file("x/y.txt", "");
        let got = trash_for(&f, &home, 1000).unwrap();
        assert_eq!(got, home);
        assert!(home.files().is_dir() && home.info().is_dir());
        // The top directory is at least the temp dir's mount, never below it.
        let top = topdir_of(&f).unwrap();
        assert!(f.starts_with(&top) || std::fs::canonicalize(&f).unwrap().starts_with(&top));
    }

    #[test]
    fn a_sticky_shared_trash_is_preferred_to_the_private_one() {
        let t = Tmp::new();
        let top = t.dir("mnt");
        let plain = topdir_trash(&top, 1000);
        assert_eq!(plain.root, top.join(".Trash-1000"));
        let shared = t.dir("mnt/.Trash");
        use std::os::unix::fs::PermissionsExt;
        // Not sticky: unusable.
        assert_eq!(topdir_trash(&top, 1000).root, top.join(".Trash-1000"));
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777)).unwrap();
        assert_eq!(topdir_trash(&top, 1000).root, shared.join("1000"));
        // A symlink named .Trash is refused.
        std::fs::remove_dir(&shared).unwrap();
        std::os::unix::fs::symlink(t.path(), top.join(".Trash")).unwrap();
        assert_eq!(topdir_trash(&top, 1000).root, top.join(".Trash-1000"));
    }
}
