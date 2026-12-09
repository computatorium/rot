//! File operations: copy, move, trash, restore, delete. Runs on a worker
//! thread; the UI hears about progress and answers conflicts through the
//! closures of [`Engine`].
//!
//! Rules: symlinks are never followed when copying (they are recreated) or
//! deleting (the link goes, not its target); a folder is never copied or
//! moved into itself; files are written under a temporary name and renamed
//! into place, so a cancelled or failed copy leaves no half file; modification
//! time and permissions are preserved (ownership cannot be).

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use crate::fmt;
use crate::trash::{self, TrashDir};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub verb: &'static str,
    pub done_items: u64,
    pub total_items: u64,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub current: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Replace,
    Skip,
    /// Keep both: the new one gets another name.
    KeepBoth,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub res: Resolution,
    /// Use this answer for every further conflict of the operation.
    pub all: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Side {
    pub path: PathBuf,
    pub size: u64,
    pub mtime: i64,
    pub is_dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub incoming: Side,
    pub existing: Side,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub done: u64,
    pub skipped: u64,
    /// "path: reason", one per failed item.
    pub errors: Vec<String>,
    pub cancelled: bool,
    /// Top-level results (new locations), to select afterwards.
    pub created: Vec<PathBuf>,
}

impl Outcome {
    #[cfg(test)]
    pub fn ok(&self) -> bool {
        self.errors.is_empty() && !self.cancelled
    }
}

struct Stop;
type Flow = Result<(), Stop>;

pub struct Engine<'a> {
    cancel: &'a dyn Fn() -> bool,
    progress: &'a mut dyn FnMut(&Progress),
    ask: &'a mut dyn FnMut(&Conflict) -> Answer,
    sticky: Option<Resolution>,
    p: Progress,
    out: Outcome,
    last: Option<Instant>,
}

const BUF: usize = 1 << 20;
const THROTTLE: Duration = Duration::from_millis(80);

fn err(path: &Path, e: &dyn std::fmt::Display) -> String {
    format!("{}: {e}", path.display())
}

fn lstat(p: &Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(p).ok()
}

fn side(p: &Path, m: &fs::Metadata) -> Side {
    Side {
        path: p.to_path_buf(),
        size: if m.is_dir() { 0 } else { m.len() },
        mtime: m.mtime(),
        is_dir: m.is_dir(),
    }
}

/// `name (copy).ext`, `name (copy 2).ext`…
pub fn copy_name(base: &OsStr, n: u32) -> OsString {
    let tag = if n <= 1 {
        " (copy)".to_string()
    } else {
        format!(" (copy {n})")
    };
    let b = base.as_bytes();
    let (stem, ext) = match b.iter().rposition(|c| *c == b'.').filter(|i| *i > 0) {
        Some(i) => b.split_at(i),
        None => (b, &b[b.len()..]),
    };
    let mut out = stem.to_vec();
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(ext);
    OsString::from_vec(out)
}

/// A name next to `p` that does not exist yet.
pub fn unique_sibling(p: &Path) -> PathBuf {
    let base = p.file_name().unwrap_or_default();
    let dir = p.parent().unwrap_or(Path::new("/"));
    (1..)
        .map(|n| dir.join(copy_name(base, n)))
        .find(|c| lstat(c).is_none())
        .unwrap_or_else(|| p.to_path_buf())
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// A short hidden name next to `p` for work in progress. Short on purpose:
/// a name derived from `p`'s own would overflow the 255-byte limit.
fn temp_sibling(p: &Path) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    p.with_file_name(format!(".rot-part-{}-{n}", std::process::id()))
}

/// Best-effort removal of leftovers; ignores cancellation and errors.
pub fn discard(p: &Path) {
    match lstat(p) {
        Some(m) if m.is_dir() => {
            let _ = fs::remove_dir_all(p);
        }
        Some(_) => {
            let _ = fs::remove_file(p);
        }
        None => {}
    }
}

/// Atomically exchange two paths (`renameat2(RENAME_EXCHANGE)`).
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use std::ffi::CString;
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (ca, cb) = (c(a)?, c(b)?);
    // SAFETY: two valid NUL-terminated paths; the syscall only reads them.
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            ca.as_ptr(),
            libc::AT_FDCWD,
            cb.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Put `new` at `dst`, replacing what is there, without a moment where `dst`
/// is missing or partial. Returns where the old content now is (to delete).
fn install(new: &Path, dst: &Path) -> io::Result<Option<PathBuf>> {
    install_via(new, dst, true)
}

fn install_via(new: &Path, dst: &Path, use_exchange: bool) -> io::Result<Option<PathBuf>> {
    let new_dir = lstat(new).is_some_and(|m| m.is_dir());
    match lstat(dst) {
        None => {
            fs::rename(new, dst)?;
            Ok(None)
        }
        // rename(2) replaces a non-folder atomically.
        Some(d) if !d.is_dir() && !new_dir => {
            fs::rename(new, dst)?;
            Ok(None)
        }
        Some(_) => {
            if use_exchange {
                match exchange(new, dst) {
                    Ok(()) => return Ok(Some(new.to_path_buf())),
                    Err(e)
                        if matches!(
                            e.raw_os_error(),
                            Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP)
                        ) => {}
                    Err(e) => return Err(e),
                }
            }
            // No exchange: set the old one aside, move the new one in, and
            // put the old one back if that fails.
            let aside = temp_sibling(dst);
            fs::rename(dst, &aside)?;
            if let Err(e) = fs::rename(new, dst) {
                let _ = fs::rename(&aside, dst);
                return Err(e);
            }
            Ok(Some(aside))
        }
    }
}

/// Is `dest` the folder `src` or somewhere inside it?
pub fn into_itself(src: &Path, dest: &Path) -> bool {
    if !lstat(src).is_some_and(|m| m.is_dir()) {
        return false;
    }
    let s = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let d = fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf());
    d.starts_with(&s)
}

/// Items and bytes below `p` (links and special files count as one item).
pub fn scan(p: &Path, cancel: &dyn Fn() -> bool) -> (u64, u64) {
    let Some(m) = lstat(p) else { return (0, 0) };
    if !m.is_dir() {
        return (1, m.len());
    }
    let (mut items, mut bytes) = (1, 0);
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            if cancel() {
                break;
            }
            let (i, b) = scan(&e.path(), cancel);
            items += i;
            bytes += b;
        }
    }
    (items, bytes)
}

impl<'a> Engine<'a> {
    pub fn new(
        verb: &'static str,
        cancel: &'a dyn Fn() -> bool,
        progress: &'a mut dyn FnMut(&Progress),
        ask: &'a mut dyn FnMut(&Conflict) -> Answer,
    ) -> Engine<'a> {
        Engine {
            cancel,
            progress,
            ask,
            sticky: None,
            p: Progress {
                verb,
                ..Progress::default()
            },
            out: Outcome::default(),
            last: None,
        }
    }

    fn check(&self) -> Flow {
        if (self.cancel)() { Err(Stop) } else { Ok(()) }
    }

    fn emit(&mut self, force: bool) {
        let now = Instant::now();
        if force || self.last.is_none_or(|l| now.duration_since(l) >= THROTTLE) {
            self.last = Some(now);
            (self.progress)(&self.p);
        }
    }

    fn item_done(&mut self, current: &Path) {
        self.p.done_items += 1;
        self.out.done += 1;
        self.p.current = current
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        self.emit(false);
    }

    fn fail(&mut self, path: &Path, e: &dyn std::fmt::Display) {
        self.out.errors.push(err(path, e));
    }

    fn finish(mut self, r: Flow) -> Outcome {
        if r.is_err() {
            self.out.cancelled = true;
        }
        self.emit(true);
        self.out
    }

    fn resolve(&mut self, c: &Conflict) -> Resolution {
        if let Some(r) = self.sticky {
            return r;
        }
        let a = (self.ask)(c);
        if a.all || a.res == Resolution::Cancel {
            self.sticky = Some(a.res);
        }
        a.res
    }

    // ── remove ──────────────────────────────────────────────────────────

    /// Remove `p` and everything below it. A symlink is removed itself.
    fn remove_all(&mut self, p: &Path, count: bool) -> Flow {
        self.check()?;
        let Some(m) = lstat(p) else { return Ok(()) };
        if m.is_dir() {
            match fs::read_dir(p) {
                Ok(rd) => {
                    for e in rd.flatten() {
                        self.remove_all(&e.path(), count)?;
                    }
                }
                Err(e) => {
                    self.fail(p, &e);
                    return Ok(());
                }
            }
            match fs::remove_dir(p) {
                Ok(()) => {
                    if count {
                        self.item_done(p);
                    }
                }
                Err(e) => self.fail(p, &e),
            }
        } else {
            match fs::remove_file(p) {
                Ok(()) => {
                    if count {
                        self.item_done(p);
                    }
                }
                Err(e) => self.fail(p, &e),
            }
        }
        Ok(())
    }

    /// Delete permanently.
    pub fn delete(mut self, paths: &[PathBuf]) -> Outcome {
        let r = (|| {
            for p in paths {
                let (i, b) = scan(p, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
            }
            self.check()?;
            for p in paths {
                self.remove_all(p, true)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    // ── copy ────────────────────────────────────────────────────────────

    fn copy_file(&mut self, src: &Path, dst: &Path, m: &fs::Metadata) -> Flow {
        let mut input = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(src)
        {
            Ok(f) => f,
            Err(e) => {
                self.fail(src, &e);
                return Ok(());
            }
        };
        let tmp = temp_sibling(dst);
        let mut out = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
        {
            Ok(f) => f,
            Err(e) => {
                self.fail(dst, &e);
                return Ok(());
            }
        };
        let mut buf = vec![0u8; BUF];
        let result: Result<(), io::Error> = (|| {
            loop {
                if (self.cancel)() {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                self.p.done_bytes += n as u64;
                self.emit(false);
            }
            out.set_permissions(fs::Permissions::from_mode(m.mode() & 0o7777))?;
            let mut times = FileTimes::new();
            if let Ok(a) = m.accessed() {
                times = times.set_accessed(a);
            }
            if let Ok(t) = m.modified() {
                times = times.set_modified(t);
            }
            out.set_times(times)?;
            out.sync_all()?;
            Ok(())
        })();
        drop(out);
        match result {
            Ok(()) => match fs::rename(&tmp, dst) {
                Ok(()) => Ok(()),
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    self.fail(dst, &e);
                    Ok(())
                }
            },
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                if e.kind() == io::ErrorKind::Interrupted && (self.cancel)() {
                    return Err(Stop);
                }
                self.fail(dst, &e);
                Ok(())
            }
        }
    }

    /// Replace `dst` by a copy of `src`: the copy is made under a temporary
    /// name next to `dst` and only a complete one is swapped in, so a failure
    /// or cancel leaves `dst` exactly as it was.
    fn replace_copy(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        let stage = temp_sibling(dst);
        let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
        let r = self.copy_entry(src, &stage, false);
        if r.is_err() || self.out.errors.len() != errs || self.out.skipped != skipped {
            discard(&stage);
            return r;
        }
        match install(&stage, dst) {
            Ok(old) => {
                if let Some(o) = old {
                    discard(&o);
                }
                if top {
                    self.out.created.push(dst.to_path_buf());
                }
            }
            Err(e) => {
                discard(&stage);
                self.fail(dst, &e);
            }
        }
        Ok(())
    }

    /// Replace `dst` by moving `src` onto it (atomic on one filesystem,
    /// otherwise a safe replacing copy and removal of `src`).
    fn replace_move(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        match install(src, dst) {
            Ok(old) => {
                if let Some(o) = old {
                    discard(&o);
                }
                if top {
                    self.out.created.push(dst.to_path_buf());
                }
                self.item_done(dst);
            }
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                let (i, b) = scan(src, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
                let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
                self.replace_copy(src, dst, top)?;
                if self.out.errors.len() == errs && self.out.skipped == skipped {
                    self.remove_all(src, false)?;
                }
            }
            Err(e) => self.fail(src, &e),
        }
        Ok(())
    }

    /// Copy `src` to exactly `dst`, asking when `dst` exists.
    fn copy_entry(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        self.check()?;
        let Some(m) = lstat(src) else {
            self.fail(src, &"it no longer exists");
            return Ok(());
        };
        let mut dst = dst.to_path_buf();
        if let Some(dm) = lstat(&dst) {
            let same = dm.dev() == m.dev() && dm.ino() == m.ino();
            if same {
                dst = unique_sibling(&dst);
            } else if m.is_dir() && dm.is_dir() {
                // Folders merge; only files inside can conflict.
            } else {
                match self.resolve(&Conflict {
                    incoming: side(src, &m),
                    existing: side(&dst, &dm),
                }) {
                    Resolution::Cancel => return Err(Stop),
                    Resolution::Skip => {
                        self.out.skipped += 1;
                        let (i, b) = scan(src, self.cancel);
                        self.p.done_items += i;
                        self.p.done_bytes += b;
                        return Ok(());
                    }
                    Resolution::KeepBoth => dst = unique_sibling(&dst),
                    Resolution::Replace => return self.replace_copy(src, &dst, top),
                }
            }
        }
        if m.is_dir() {
            if lstat(&dst).is_none()
                && let Err(e) = fs::create_dir(&dst)
            {
                self.fail(&dst, &e);
                return Ok(());
            }
            match fs::read_dir(src) {
                Ok(rd) => {
                    for e in rd.flatten() {
                        self.copy_entry(&e.path(), &dst.join(e.file_name()), false)?;
                    }
                }
                Err(e) => self.fail(src, &e),
            }
            let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(m.mode() & 0o7777));
            if let Ok(f) = File::open(&dst) {
                let mut t = FileTimes::new();
                if let Ok(a) = m.accessed() {
                    t = t.set_accessed(a);
                }
                if let Ok(mt) = m.modified() {
                    t = t.set_modified(mt);
                }
                let _ = f.set_times(t);
            }
        } else if m.file_type().is_symlink() {
            match fs::read_link(src).and_then(|t| std::os::unix::fs::symlink(t, &dst)) {
                Ok(()) => {}
                Err(e) => {
                    self.fail(&dst, &e);
                    return Ok(());
                }
            }
        } else if m.is_file() {
            self.copy_file(src, &dst, &m)?;
            if lstat(&dst).is_none() {
                return Ok(());
            }
        } else {
            self.fail(src, &"not a regular file, folder or link; not copied");
            return Ok(());
        }
        if top {
            self.out.created.push(dst.clone());
        }
        self.item_done(&dst);
        Ok(())
    }

    /// Copy `srcs` into `dest_dir`.
    pub fn copy(mut self, srcs: &[PathBuf], dest_dir: &Path) -> Outcome {
        let r = (|| {
            let mut todo = Vec::new();
            for s in srcs {
                if into_itself(s, dest_dir) {
                    self.fail(s, &"a folder cannot be copied into itself");
                    continue;
                }
                let (i, b) = scan(s, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
                todo.push(s);
            }
            self.check()?;
            for s in todo {
                let name = crate::model::file_name(s);
                self.copy_entry(s, &dest_dir.join(name), true)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    // ── move ────────────────────────────────────────────────────────────

    /// Move `src` to exactly `dst`: rename, or copy and delete across
    /// filesystems.
    fn move_entry(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        self.check()?;
        let Some(m) = lstat(src) else {
            self.fail(src, &"it no longer exists");
            return Ok(());
        };
        let mut dst = dst.to_path_buf();
        if let Some(dm) = lstat(&dst) {
            if dm.dev() == m.dev() && dm.ino() == m.ino() {
                // Moving onto itself: nothing to do.
                self.item_done(&dst);
                return Ok(());
            }
            if m.is_dir() && dm.is_dir() {
                // Merge: move the contents, then the emptied folder goes.
                match fs::read_dir(src) {
                    Ok(rd) => {
                        for e in rd.flatten() {
                            self.move_entry(&e.path(), &dst.join(e.file_name()), false)?;
                        }
                    }
                    Err(e) => self.fail(src, &e),
                }
                if fs::remove_dir(src).is_ok() {
                    self.item_done(&dst);
                }
                if top {
                    self.out.created.push(dst);
                }
                return Ok(());
            }
            match self.resolve(&Conflict {
                incoming: side(src, &m),
                existing: side(&dst, &dm),
            }) {
                Resolution::Cancel => return Err(Stop),
                Resolution::Skip => {
                    self.out.skipped += 1;
                    self.p.done_items += 1;
                    return Ok(());
                }
                Resolution::KeepBoth => dst = unique_sibling(&dst),
                Resolution::Replace => return self.replace_move(src, &dst, top),
            }
        }
        match fs::rename(src, &dst) {
            Ok(()) => {
                if top {
                    self.out.created.push(dst.clone());
                }
                self.item_done(&dst);
            }
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                let (i, b) = scan(src, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
                let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
                self.copy_entry(src, &dst, top)?;
                // Only a complete copy may take the original with it.
                if self.out.errors.len() == errs && self.out.skipped == skipped {
                    self.remove_all(src, false)?;
                }
            }
            Err(e) => self.fail(src, &e),
        }
        Ok(())
    }

    /// Move `srcs` into `dest_dir`.
    pub fn move_to(mut self, srcs: &[PathBuf], dest_dir: &Path) -> Outcome {
        let r = (|| {
            self.p.total_items = srcs.len() as u64;
            for s in srcs {
                if into_itself(s, dest_dir) {
                    self.fail(s, &"a folder cannot be moved into itself");
                    continue;
                }
                let name = crate::model::file_name(s);
                self.move_entry(s, &dest_dir.join(name), true)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    /// Rename `from` to `to` (same folder). Never replaces: an existing
    /// `to` is an error.
    pub fn rename(mut self, from: &Path, to: &Path) -> Outcome {
        if lstat(to).is_some() {
            self.fail(to, &"a file or folder with this name already exists");
        } else {
            match fs::rename(from, to) {
                Ok(()) => {
                    self.out.created.push(to.to_path_buf());
                    self.out.done += 1;
                }
                Err(e) => self.fail(from, &e),
            }
        }
        self.finish(Ok(()))
    }

    pub fn make_dir(mut self, path: &Path) -> Outcome {
        match fs::create_dir(path) {
            Ok(()) => {
                self.out.created.push(path.to_path_buf());
                self.out.done += 1;
            }
            Err(e) => self.fail(path, &e),
        }
        self.finish(Ok(()))
    }

    // ── trash ───────────────────────────────────────────────────────────

    /// Move to the Trash: a rename into the trash of the file's
    /// filesystem, or (no trash there) a copy into the home trash and
    /// removal of the original.
    pub fn trash(mut self, paths: &[PathBuf], home: &TrashDir, uid: u32) -> Outcome {
        let r = (|| {
            self.p.total_items = paths.len() as u64;
            for p in paths {
                self.check()?;
                self.trash_one(p, home, uid)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    fn trash_one(&mut self, p: &Path, home: &TrashDir, uid: u32) -> Flow {
        if lstat(p).is_none() {
            self.fail(p, &"it no longer exists");
            return Ok(());
        }
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        };
        let now = fmt::iso_local(now_secs());
        let (dir, direct) = match trash::trash_for(&abs, home, uid) {
            Ok(d) => (d, true),
            Err(_) => match trash::ensure(home) {
                Ok(()) => (home.clone(), false),
                Err(e) => {
                    self.fail(p, &format!("no trash is available: {e}"));
                    return Ok(());
                }
            },
        };
        let res = match trash::reserve(&dir, &abs, &now) {
            Ok(r) => r,
            Err(e) => {
                self.fail(p, &e);
                return Ok(());
            }
        };
        if direct {
            match fs::rename(&abs, &res.file) {
                Ok(()) => {
                    self.item_done(p);
                    return Ok(());
                }
                Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
                Err(e) => {
                    let _ = fs::remove_file(&res.info);
                    self.fail(p, &e);
                    return Ok(());
                }
            }
        }
        // Copy into the trash, then remove the original; any problem undoes
        // the copy so nothing is trashed twice or half.
        let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
        let created = self.out.created.len();
        let (i, b) = scan(&abs, self.cancel);
        self.p.total_items += i;
        self.p.total_bytes += b;
        let r = self.copy_entry(&abs, &res.file, false);
        let clean = r.is_ok() && self.out.errors.len() == errs && self.out.skipped == skipped;
        self.out.created.truncate(created);
        let removed = clean && {
            let before = self.out.errors.len();
            let r2 = self.remove_all(&abs, false);
            r2.is_ok() && self.out.errors.len() == before
        };
        if !removed {
            // Not remove_all: a cancel must not stop this cleanup.
            discard(&res.file);
            let _ = fs::remove_file(&res.info);
        }
        r
    }

    /// Put trashed items back where they came from.
    pub fn restore(mut self, items: &[Restore]) -> Outcome {
        let r = (|| {
            self.p.total_items = items.len() as u64;
            for it in items {
                self.check()?;
                if let Some(parent) = it.original.parent()
                    && let Err(e) = fs::create_dir_all(parent)
                {
                    self.fail(&it.original, &e);
                    continue;
                }
                let before = (self.out.errors.len(), self.out.skipped);
                self.move_entry(&it.stored, &it.original, true)?;
                if lstat(&it.stored).is_none()
                    && before == (self.out.errors.len(), self.out.skipped)
                {
                    let _ = fs::remove_file(&it.info);
                }
            }
            Ok(())
        })();
        self.finish(r)
    }

    /// Delete everything in the given trashes.
    pub fn empty_trash(mut self, dirs: &[TrashDir]) -> Outcome {
        let r = (|| {
            let mut all = Vec::new();
            for d in dirs {
                for sub in [d.files(), d.info()] {
                    if let Ok(rd) = fs::read_dir(&sub) {
                        all.extend(rd.flatten().map(|e| e.path()));
                    }
                }
            }
            for p in &all {
                let (i, b) = scan(p, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
            }
            for p in &all {
                self.remove_all(p, true)?;
            }
            Ok(())
        })();
        self.finish(r)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restore {
    pub stored: PathBuf,
    pub info: PathBuf,
    pub original: PathBuf,
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Folder size, item counts and the time it took, for the Properties
/// dialog (links are not followed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub unreadable: u64,
}

pub fn totals(p: &Path, cancel: &dyn Fn() -> bool) -> Totals {
    let mut t = Totals::default();
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        if cancel() {
            break;
        }
        let Some(m) = lstat(&d) else {
            t.unreadable += 1;
            continue;
        };
        if m.is_dir() {
            t.folders += 1;
            match fs::read_dir(&d) {
                Ok(rd) => stack.extend(rd.flatten().map(|e| e.path())),
                Err(_) => t.unreadable += 1,
            }
        } else {
            t.files += 1;
            // Hard links count once.
            if m.nlink() > 1 && !seen.insert((m.dev(), m.ino())) {
                continue;
            }
            t.bytes += m.len();
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::testutil::Tmp;
    use crate::trash::home_trash;
    use std::cell::{Cell, RefCell};

    struct Run {
        asked: RefCell<Vec<Conflict>>,
        answers: RefCell<Vec<Answer>>,
        progress: RefCell<Vec<Progress>>,
        cancel: Cell<bool>,
    }

    impl Run {
        fn new(answers: &[(Resolution, bool)]) -> Run {
            Run {
                asked: RefCell::default(),
                answers: RefCell::new(
                    answers
                        .iter()
                        .rev()
                        .map(|(res, all)| Answer {
                            res: *res,
                            all: *all,
                        })
                        .collect(),
                ),
                progress: RefCell::default(),
                cancel: Cell::new(false),
            }
        }

        fn go<R>(&self, f: impl FnOnce(Engine<'_>) -> R) -> R {
            let cancel = || self.cancel.get();
            let mut progress = |p: &Progress| self.progress.borrow_mut().push(p.clone());
            let mut ask = |c: &Conflict| {
                self.asked.borrow_mut().push(c.clone());
                self.answers
                    .borrow_mut()
                    .pop()
                    .expect("unexpected conflict")
            };
            f(Engine::new("Testing", &cancel, &mut progress, &mut ask))
        }
    }

    fn read(p: &Path) -> String {
        fs::read_to_string(p).unwrap()
    }

    #[test]
    fn copies_files_and_folders_with_mtime_and_permissions() {
        let t = Tmp::new();
        let a = t.file("src/tree/a.txt", "alpha");
        t.file("src/tree/sub/b.bin", "beta");
        let exec = t.file("src/tree/run.sh", "#!/bin/sh\n");
        fs::set_permissions(&exec, fs::Permissions::from_mode(0o750)).unwrap();
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::open(&a)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old))
            .unwrap();
        fs::set_permissions(
            t.path().join("src/tree/sub"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let dest = t.dir("dest");
        let run = Run::new(&[]);
        let out = run.go(|e| e.copy(&[t.path().join("src/tree")], &dest));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&dest.join("tree/a.txt")), "alpha");
        assert_eq!(read(&dest.join("tree/sub/b.bin")), "beta");
        let m = fs::metadata(dest.join("tree/a.txt")).unwrap();
        assert_eq!(m.modified().unwrap(), old, "mtime preserved");
        assert_eq!(
            fs::metadata(dest.join("tree/run.sh")).unwrap().mode() & 0o7777,
            0o750
        );
        assert_eq!(
            fs::metadata(dest.join("tree/sub")).unwrap().mode() & 0o7777,
            0o700
        );
        assert_eq!(out.created, vec![dest.join("tree")]);
        assert!(a.exists(), "copy keeps the source");
        // No temporary leftovers.
        assert!(fs::read_dir(dest.join("tree")).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains("rot-part")
        }));
        let last = run.progress.borrow().last().cloned().unwrap();
        assert_eq!(last.total_items, 5);
        assert_eq!(last.done_items, 5);
        assert_eq!(last.total_bytes, 5 + 4 + 10);
    }

    #[test]
    fn symlinks_are_copied_as_links_not_followed() {
        let t = Tmp::new();
        let secret = t.file("outside/secret.txt", "s");
        t.dir("src/d");
        std::os::unix::fs::symlink(&secret, t.path().join("src/d/link")).unwrap();
        std::os::unix::fs::symlink(t.path().join("outside"), t.path().join("src/dirlink")).unwrap();
        let dest = t.dir("dest");
        let run = Run::new(&[]);
        let out = run.go(|e| {
            e.copy(
                &[t.path().join("src/d"), t.path().join("src/dirlink")],
                &dest,
            )
        });
        assert!(out.ok(), "{:?}", out.errors);
        let l = fs::symlink_metadata(dest.join("d/link")).unwrap();
        assert!(l.file_type().is_symlink());
        assert_eq!(fs::read_link(dest.join("d/link")).unwrap(), secret);
        let dl = fs::symlink_metadata(dest.join("dirlink")).unwrap();
        assert!(
            dl.file_type().is_symlink(),
            "a linked folder is a link, not a copy"
        );
    }

    #[test]
    fn deleting_never_follows_symlinks() {
        let t = Tmp::new();
        let keep = t.file("outside/keep.txt", "k");
        t.file("victim/x.txt", "x");
        std::os::unix::fs::symlink(t.path().join("outside"), t.path().join("victim/link")).unwrap();
        let run = Run::new(&[]);
        let out = run.go(|e| e.delete(&[t.path().join("victim")]));
        assert!(out.ok(), "{:?}", out.errors);
        assert!(!t.path().join("victim").exists());
        assert!(keep.exists(), "the link's target survives");
        assert_eq!(out.done, 3);
    }

    #[test]
    fn a_folder_is_refused_into_itself_and_its_children() {
        let t = Tmp::new();
        t.file("a/b/c.txt", "c");
        let run = Run::new(&[]);
        let out = run.go(|e| e.copy(&[t.path().join("a")], &t.path().join("a/b")));
        assert_eq!(out.errors.len(), 1);
        assert!(out.errors[0].contains("into itself"));
        assert!(!t.path().join("a/b/a").exists());
        let out = run.go(|e| e.move_to(&[t.path().join("a")], &t.path().join("a")));
        assert_eq!(out.errors.len(), 1);
        assert!(t.path().join("a/b/c.txt").exists());
        // A sibling whose name merely starts the same is fine.
        t.dir("ab");
        let out = run.go(|e| e.copy(&[t.path().join("a")], &t.path().join("ab")));
        assert!(out.ok(), "{:?}", out.errors);
    }

    #[test]
    fn conflicts_replace_skip_and_keep_both() {
        let t = Tmp::new();
        let (a, b, c) = (
            t.file("src/a", "new-a"),
            t.file("src/b", "new-b"),
            t.file("src/c", "new-c"),
        );
        let dest = t.dir("dest");
        t.file("dest/a", "old-a");
        t.file("dest/b", "old-b");
        t.file("dest/c", "old-c");
        let run = Run::new(&[
            (Resolution::Replace, false),
            (Resolution::Skip, false),
            (Resolution::KeepBoth, false),
        ]);
        let out = run.go(|e| e.copy(&[a, b, c], &dest));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&dest.join("a")), "new-a");
        assert_eq!(read(&dest.join("b")), "old-b");
        assert_eq!(read(&dest.join("c")), "old-c");
        assert_eq!(read(&dest.join("c (copy)")), "new-c");
        assert_eq!(out.skipped, 1);
        let asked = run.asked.borrow();
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[0].existing.size, 5);
        assert_eq!(asked[0].incoming.path, t.path().join("src/a"));
    }

    #[test]
    fn apply_to_all_asks_once() {
        let t = Tmp::new();
        let dest = t.dir("dest");
        let srcs: Vec<PathBuf> = (0..4)
            .map(|i| {
                t.file(&format!("dest/f{i}"), "old");
                t.file(&format!("src/f{i}"), "new")
            })
            .collect();
        let run = Run::new(&[(Resolution::Replace, true)]);
        let out = run.go(|e| e.copy(&srcs, &dest));
        assert!(out.ok());
        assert_eq!(run.asked.borrow().len(), 1);
        assert!((0..4).all(|i| read(&dest.join(format!("f{i}"))) == "new"));
    }

    #[test]
    fn copying_onto_itself_keeps_both_without_asking() {
        let t = Tmp::new();
        let f = t.file("here/doc.txt", "x");
        let run = Run::new(&[]);
        let out = run.go(|e| e.copy(&[f], &t.path().join("here")));
        assert!(out.ok());
        assert_eq!(read(&t.path().join("here/doc (copy).txt")), "x");
        assert!(run.asked.borrow().is_empty());
    }

    #[test]
    fn folders_merge_and_a_file_can_replace_a_folder() {
        let t = Tmp::new();
        t.file("src/d/new.txt", "n");
        t.file("src/d/both.txt", "src");
        t.file("dest/d/old.txt", "o");
        t.file("dest/d/both.txt", "dest");
        t.file("src/thing", "file");
        t.file("dest/thing/inner.txt", "i");
        let run = Run::new(&[(Resolution::Skip, false), (Resolution::Replace, false)]);
        let out = run.go(|e| {
            e.copy(
                &[t.path().join("src/d"), t.path().join("src/thing")],
                &t.path().join("dest"),
            )
        });
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&t.path().join("dest/d/new.txt")), "n");
        assert_eq!(read(&t.path().join("dest/d/old.txt")), "o");
        assert_eq!(read(&t.path().join("dest/d/both.txt")), "dest", "skipped");
        assert_eq!(
            read(&t.path().join("dest/thing")),
            "file",
            "folder replaced"
        );
    }

    #[test]
    fn cancelling_stops_and_leaves_no_partial_file() {
        let t = Tmp::new();
        let big = t.dir("src");
        for i in 0..5 {
            fs::write(big.join(format!("f{i}")), vec![7u8; 3 << 20]).unwrap();
        }
        let dest = t.dir("dest");
        let run = Run::new(&[]);
        let cancel_after = Cell::new(0);
        let cancel = || {
            // Cancel once a few checks have passed (mid-copy).
            cancel_after.set(cancel_after.get() + 1);
            cancel_after.get() > 12
        };
        let mut progress = |_: &Progress| {};
        let mut ask = |_: &Conflict| Answer {
            res: Resolution::Skip,
            all: true,
        };
        let out = Engine::new("Copying", &cancel, &mut progress, &mut ask).copy(&[big], &dest);
        assert!(out.cancelled);
        assert!(!out.ok());
        let names: Vec<String> = fs::read_dir(dest.join("src"))
            .map(|rd| {
                rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            names.iter().all(|n| !n.contains("rot-part")),
            "no temporary files: {names:?}"
        );
        assert!(names.len() < 5);
        drop(run);
    }

    #[test]
    fn moving_renames_and_resolves_conflicts() {
        let t = Tmp::new();
        let a = t.file("src/a.txt", "a");
        t.file("src/dir/x", "x");
        let dest = t.dir("dest");
        t.file("dest/a.txt", "old");
        let run = Run::new(&[(Resolution::KeepBoth, false)]);
        let out = run.go(|e| e.move_to(&[a.clone(), t.path().join("src/dir")], &dest));
        assert!(out.ok(), "{:?}", out.errors);
        assert!(!a.exists());
        assert_eq!(read(&dest.join("a.txt")), "old");
        assert_eq!(read(&dest.join("a (copy).txt")), "a");
        assert_eq!(read(&dest.join("dir/x")), "x");
        assert!(!t.path().join("src/dir").exists());
        assert_eq!(out.created.len(), 2);
    }

    #[test]
    fn move_merges_folders_and_keeps_skipped_files_in_the_source() {
        let t = Tmp::new();
        t.file("src/d/a", "1");
        t.file("src/d/b", "2");
        t.file("dest/d/b", "keep");
        let run = Run::new(&[(Resolution::Skip, false)]);
        let out = run.go(|e| e.move_to(&[t.path().join("src/d")], &t.path().join("dest")));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&t.path().join("dest/d/a")), "1");
        assert_eq!(read(&t.path().join("dest/d/b")), "keep");
        assert_eq!(read(&t.path().join("src/d/b")), "2", "skipped file stays");
        assert!(!t.path().join("src/d/a").exists());
    }

    #[test]
    fn rename_and_new_folder_never_replace() {
        let t = Tmp::new();
        let a = t.file("a", "a");
        t.file("b", "b");
        let run = Run::new(&[]);
        let out = run.go(|e| e.rename(&a, &t.path().join("b")));
        assert_eq!(out.errors.len(), 1);
        assert_eq!(read(&t.path().join("b")), "b");
        let out = run.go(|e| e.rename(&a, &t.path().join("c")));
        assert!(out.ok());
        assert!(t.path().join("c").exists() && !a.exists());
        let out = run.go(|e| e.make_dir(&t.path().join("new")));
        assert!(out.ok() && t.path().join("new").is_dir());
        let out = run.go(|e| e.make_dir(&t.path().join("new")));
        assert!(!out.ok());
    }

    #[test]
    fn trash_then_restore_round_trip_with_collisions() {
        let t = Tmp::new();
        let home = home_trash(&t.dir("data"));
        let uid = unsafe { libc::getuid() };
        let f1 = t.file("docs/a.txt", "first");
        let run = Run::new(&[]);
        let out = run.go(|e| e.trash(std::slice::from_ref(&f1), &home, uid));
        assert!(out.ok(), "{:?}", out.errors);
        assert!(!f1.exists());
        let f2 = t.file("docs/a.txt", "second");
        let out = run.go(|e| e.trash(std::slice::from_ref(&f2), &home, uid));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&home.files().join("a.txt")), "first");
        assert_eq!(read(&home.files().join("a.2.txt")), "second");
        let info = read(&home.info().join("a.2.txt.trashinfo"));
        assert!(info.starts_with("[Trash Info]\nPath="));
        assert!(info.contains(&format!(
            "Path={}",
            rot_desktop::percent_encode(&f1.to_string_lossy())
        )));
        // Restore both: the second finds the first's place taken.
        let db = crate::mime::MimeDb::from_globs("");
        let items = trash::list(std::slice::from_ref(&home), &db);
        assert_eq!(items.len(), 2);
        let restores: Vec<Restore> = items
            .iter()
            .map(|i| Restore {
                stored: i.path.clone(),
                info: i.trashed.as_ref().unwrap().info.clone(),
                original: i.trashed.as_ref().unwrap().original.clone(),
            })
            .collect();
        let run = Run::new(&[(Resolution::KeepBoth, false)]);
        let out = run.go(|e| e.restore(&restores));
        assert!(out.ok(), "{:?}", out.errors);
        let mut got = vec![read(&f1), read(&unique_name_of(&f1))];
        got.sort();
        assert_eq!(got, ["first", "second"]);
        assert!(
            trash::list(std::slice::from_ref(&home), &db).is_empty(),
            "infos are gone"
        );
    }

    fn unique_name_of(p: &Path) -> PathBuf {
        p.with_file_name("a (copy).txt")
    }

    #[test]
    fn trashing_a_folder_with_a_link_and_emptying() {
        let t = Tmp::new();
        let home = home_trash(&t.dir("data"));
        let uid = unsafe { libc::getuid() };
        let outside = t.file("outside/keep", "k");
        t.file("dir/x", "x");
        std::os::unix::fs::symlink(t.path().join("outside"), t.path().join("dir/l")).unwrap();
        let run = Run::new(&[]);
        let out = run.go(|e| e.trash(&[t.path().join("dir")], &home, uid));
        assert!(out.ok(), "{:?}", out.errors);
        assert!(!t.path().join("dir").exists());
        assert!(
            home.files()
                .join("dir/l")
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let out = run.go(|e| e.empty_trash(std::slice::from_ref(&home)));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(fs::read_dir(home.files()).unwrap().count(), 0);
        assert_eq!(fs::read_dir(home.info()).unwrap().count(), 0);
        assert!(outside.exists(), "emptying does not follow links");
    }

    #[test]
    fn totals_count_files_folders_and_bytes() {
        let t = Tmp::new();
        t.file("d/a", "123");
        t.file("d/s/b", "45");
        std::os::unix::fs::symlink("/", t.path().join("d/l")).unwrap();
        let tot = totals(&t.path().join("d"), &|| false);
        assert_eq!(tot.folders, 2);
        assert_eq!(
            tot.files, 3,
            "the link counts as an item, size of the link itself"
        );
        assert!(tot.bytes >= 5);
    }

    #[test]
    fn copy_names_keep_extensions() {
        assert_eq!(copy_name("a.tar.gz".as_ref(), 1), "a.tar (copy).gz");
        assert_eq!(copy_name("dir".as_ref(), 2), "dir (copy 2)");
        assert_eq!(copy_name(".bashrc".as_ref(), 1), ".bashrc (copy)");
    }
    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".rot-part"))
            .collect()
    }

    #[test]
    fn a_failed_replace_keeps_the_original_byte_identical() {
        let t = Tmp::new();
        let big = "x".repeat(3 * BUF);
        t.file("src/f.txt", &big);
        let old = t.file("dest/f.txt", "the original");
        let calls = Cell::new(0u32);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() > 3
        };
        let mut progress = |_: &Progress| {};
        let mut ask = |_: &Conflict| Answer {
            res: Resolution::Replace,
            all: false,
        };
        let out = Engine::new("Testing", &cancel, &mut progress, &mut ask)
            .copy(&[t.path().join("src/f.txt")], &t.path().join("dest"));
        assert!(out.cancelled);
        assert_eq!(fs::read(&old).unwrap(), b"the original");
        assert!(leftovers(&t.path().join("dest")).is_empty());
    }

    #[test]
    fn replace_swaps_files_and_folders_without_a_gap() {
        let t = Tmp::new();
        t.file("src/a", "file over folder");
        t.file("src/d/in", "folder over file");
        t.file("dest/a/old", "x");
        t.file("dest/d", "y");
        let run = Run::new(&[(Resolution::Replace, true)]);
        let out = run.go(|e| {
            e.copy(
                &[t.path().join("src/a"), t.path().join("src/d")],
                &t.path().join("dest"),
            )
        });
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&t.path().join("dest/a")), "file over folder");
        assert_eq!(read(&t.path().join("dest/d/in")), "folder over file");
        assert!(leftovers(&t.path().join("dest")).is_empty());
        // Moving replaces too.
        t.file("m/a", "moved");
        let run = Run::new(&[(Resolution::Replace, true)]);
        let out = run.go(|e| e.move_to(&[t.path().join("m/a")], &t.path().join("dest")));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&t.path().join("dest/a")), "moved");
        assert!(!t.path().join("m/a").exists());
        assert!(leftovers(&t.path().join("dest")).is_empty());
    }

    #[test]
    fn install_without_exchange_swaps_and_restores_on_failure() {
        let t = Tmp::new();
        t.file("new/in", "new");
        t.file("dst", "old");
        let old = install_via(&t.path().join("new"), &t.path().join("dst"), false)
            .unwrap()
            .unwrap();
        assert_eq!(read(&t.path().join("dst/in")), "new");
        assert_eq!(read(&old), "old");
        // The new path is missing: the old content is put back.
        let r = install_via(&t.path().join("gone"), &t.path().join("dst"), false);
        assert!(r.is_err());
        assert_eq!(read(&t.path().join("dst/in")), "new");
        assert_eq!(leftovers(t.path()).len(), 1, "only the returned old copy");
    }

    #[test]
    fn long_names_copy_with_a_short_temporary_name() {
        let t = Tmp::new();
        let name = format!("{}.txt", "n".repeat(246));
        assert_eq!(name.len(), 250);
        t.file(&format!("src/{name}"), "long");
        let dest = t.dir("dest");
        let run = Run::new(&[]);
        let out = run.go(|e| e.copy(&[t.path().join("src").join(&name)], &dest));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(read(&dest.join(&name)), "long");
    }

    fn odd(rel: &[u8]) -> PathBuf {
        PathBuf::from(OsString::from_vec(rel.to_vec()))
    }

    #[test]
    fn non_utf8_names_survive_copy_keep_both_trash_and_restore() {
        let t = Tmp::new();
        let name = odd(b"caf\xe9 \xff.txt");
        let src = t.path().join("src").join(&name);
        fs::create_dir_all(src.parent().unwrap()).unwrap();
        fs::write(&src, "odd").unwrap();
        let dest = t.dir("dest");
        let run = Run::new(&[(Resolution::KeepBoth, false)]);
        let out = run.go(|e| e.copy(std::slice::from_ref(&src), &dest));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(fs::read(dest.join(&name)).unwrap(), b"odd");
        let out = run.go(|e| e.copy(std::slice::from_ref(&src), &dest));
        assert!(out.ok(), "{:?}", out.errors);
        let both = dest.join(odd(b"caf\xe9 \xff (copy).txt"));
        assert_eq!(fs::read(both).unwrap(), b"odd");

        let home = home_trash(&t.dir("data"));
        let uid = unsafe { libc::getuid() };
        let out = run.go(|e| e.trash(std::slice::from_ref(&src), &home, uid));
        assert!(out.ok(), "{:?}", out.errors);
        let items = trash::list(
            std::slice::from_ref(&home),
            &crate::mime::MimeDb::from_globs("50:text/plain:*.txt\n"),
        );
        assert_eq!(items.len(), 1);
        let tr = items[0].trashed.as_ref().unwrap();
        assert_eq!(tr.original, src, "the recorded path is byte-identical");
        let restore = Restore {
            stored: items[0].path.clone(),
            info: tr.info.clone(),
            original: tr.original.clone(),
        };
        let out = run.go(|e| e.restore(&[restore]));
        assert!(out.ok(), "{:?}", out.errors);
        assert_eq!(fs::read(&src).unwrap(), b"odd");
    }

    #[test]
    fn non_utf8_names_round_trip_through_the_clipboard() {
        let p = odd(b"/tmp/a\xffb");
        let text =
            crate::clipboard::to_gnome(crate::clipboard::ClipOp::Copy, std::slice::from_ref(&p));
        let (_, got) = crate::clipboard::parse(&text).unwrap();
        assert_eq!(got, vec![p]);
    }
    #[test]
    fn a_cancelled_folder_replace_leaves_no_staging_folder() {
        let t = Tmp::new();
        for i in 0..4 {
            t.file(&format!("src/d/f{i}"), &"z".repeat(BUF + 1));
        }
        t.file("dest/d", "original file");
        let calls = Cell::new(0u32);
        let cancel = || {
            calls.set(calls.get() + 1);
            calls.get() > 6
        };
        let mut progress = |_: &Progress| {};
        let mut ask = |_: &Conflict| Answer {
            res: Resolution::Replace,
            all: true,
        };
        let out = Engine::new("Testing", &cancel, &mut progress, &mut ask)
            .copy(&[t.path().join("src/d")], &t.path().join("dest"));
        assert!(out.cancelled);
        assert_eq!(read(&t.path().join("dest/d")), "original file");
        assert!(leftovers(&t.path().join("dest")).is_empty());
    }
}
