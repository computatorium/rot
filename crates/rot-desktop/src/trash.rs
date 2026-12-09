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
    let usable = rot_sys::fsutil::is_sticky_dir(&shared);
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
        None => (b, &[][..]),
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
            let Ok(text) = rot_sys::fsutil::read_capped(&ip, 1 << 20) else {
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
    let (original, deleted) = rot_sys::fsutil::read_capped(&r.info, 1 << 20)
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

