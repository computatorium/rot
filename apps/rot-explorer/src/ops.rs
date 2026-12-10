use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use rot_core::fmt;
use rot_desktop::trash::{self, TrashDir};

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

    KeepBoth,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub res: Resolution,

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

    pub errors: Vec<String>,
    pub cancelled: bool,

    pub created: Vec<PathBuf>,

    pub journal: Vec<Step>,
    pub irreversible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Trash(PathBuf),
    Restore(Restore),
    Move { from: PathBuf, to: PathBuf },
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
    home: &'a TrashDir,
    uid: u32,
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

pub fn copy_name(base: &OsStr, n: u32) -> OsString {
    let tag = if n <= 1 {
        " (copy)".to_string()
    } else {
        format!(" (copy {n})")
    };
    let b = base.as_bytes();
    let (stem, ext) = match b.iter().rposition(|c| *c == b'.').filter(|i| *i > 0) {
        Some(i) => b.split_at(i),
        None => (b, &[][..]),
    };
    let mut out = stem.to_vec();
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(ext);
    OsString::from_vec(out)
}

pub fn unique_sibling(p: &Path) -> PathBuf {
    let base = p.file_name().unwrap_or_default();
    let dir = p.parent().unwrap_or(Path::new("/"));
    (1..)
        .map(|n| dir.join(copy_name(base, n)))
        .find(|c| lstat(c).is_none())
        .unwrap_or_else(|| p.to_path_buf())
}

pub fn unique_sibling_named(p: &Path) -> PathBuf {
    if lstat(p).is_none() {
        return p.to_path_buf();
    }
    let base = p.file_name().unwrap_or_default();
    let dir = p.parent().unwrap_or(Path::new("/"));
    let b = base.as_bytes();
    let (stem, ext) = match b.iter().rposition(|c| *c == b'.').filter(|i| *i > 0) {
        Some(i) => b.split_at(i),
        None => (b, &[][..]),
    };
    (2..)
        .map(|n| {
            let mut name = stem.to_vec();
            name.extend_from_slice(format!(" ({n})").as_bytes());
            name.extend_from_slice(ext);
            dir.join(OsString::from_vec(name))
        })
        .find(|c| lstat(c).is_none())
        .unwrap_or_else(|| p.to_path_buf())
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
const TEMP_PREFIX: &str = ".rot-part-";

fn temp_sibling(p: &Path) -> PathBuf {
    let n = TEMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    p.with_file_name(format!("{TEMP_PREFIX}{}-{n}", std::process::id()))
}

pub fn sweep_stale(dir: &Path, uid: u32) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let me = std::process::id();
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix(TEMP_PREFIX))
            .and_then(|r| r.split('-').next())
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == me || Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        let path = e.path();
        if lstat(&path).is_some_and(|m| m.uid() == uid) {
            discard(&path);
        }
    }
}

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

pub fn into_itself(src: &Path, dest: &Path) -> bool {
    if !lstat(src).is_some_and(|m| m.is_dir()) {
        return false;
    }
    let s = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let d = fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf());
    d.starts_with(&s)
}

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
        home: &'a TrashDir,
        uid: u32,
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
            home,
            uid,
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

    fn copy_file(&mut self, src: &Path, dst: &Path, m: &fs::Metadata) -> Flow {
        let mut input = match rot_sys::fsutil::open_nofollow(src) {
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
                out.write_all(buf.get(..n).unwrap_or_default())?;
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
            Ok(()) => match rot_sys::fsutil::rename_noreplace(&tmp, dst) {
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

    fn displace(&mut self, dst: &Path) -> Flow {
        if lstat(dst).is_none() {
            return Ok(());
        }
        let home = self.home;
        self.trash_one(dst, home, self.uid, false)?;
        Ok(())
    }

    fn undisplace(&mut self, from: usize) {
        let pending = self.out.journal.split_off(from);
        for step in pending.into_iter().rev() {
            if let Step::Restore(r) = step {
                match rot_sys::fsutil::rename_noreplace(&r.stored, &r.original) {
                    Ok(()) => {
                        let _ = fs::remove_file(&r.info);
                    }
                    Err(e) => self.fail(
                        &r.original,
                        &format!("the original could not be put back and is in the Trash: {e}"),
                    ),
                }
            }
        }
    }

    fn landed(&mut self, dst: &Path, top: bool) {
        if top {
            self.out.created.push(dst.to_path_buf());
        }
        self.out.journal.push(Step::Trash(dst.to_path_buf()));
    }

    fn replace_copy(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        let stage = temp_sibling(dst);
        let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
        let r = self.copy_entry(src, &stage, false);
        if r.is_err() || self.out.errors.len() != errs || self.out.skipped != skipped {
            discard(&stage);
            return r;
        }
        let before = self.out.errors.len();
        let mark = self.out.journal.len();
        let r = self.displace(dst);
        if r.is_err() || self.out.errors.len() != before {
            discard(&stage);
            self.undisplace(mark);
            return r;
        }
        match rot_sys::fsutil::rename_noreplace(&stage, dst) {
            Ok(()) => self.landed(dst, top),
            Err(e) => {
                discard(&stage);
                self.undisplace(mark);
                self.fail(dst, &e);
            }
        }
        Ok(())
    }

    fn replace_move(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        let before = self.out.errors.len();
        let mark = self.out.journal.len();
        let r = self.displace(dst);
        if r.is_err() || self.out.errors.len() != before {
            self.undisplace(mark);
            return r;
        }
        let after = self.out.journal.len();
        let mut placed = false;
        let r = match rot_sys::fsutil::rename_noreplace(src, dst) {
            Ok(()) => {
                placed = true;
                if top {
                    self.out.created.push(dst.to_path_buf());
                }
                self.out.journal.push(Step::Move {
                    from: dst.to_path_buf(),
                    to: src.to_path_buf(),
                });
                self.item_done(dst);
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                let (i, b) = scan(src, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
                let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
                let copied = self.replace_copy(src, dst, top);
                placed =
                    copied.is_ok() && self.out.errors.len() == errs && self.out.skipped == skipped;
                if placed {
                    self.out.journal.truncate(after);
                    self.out.journal.push(Step::Move {
                        from: dst.to_path_buf(),
                        to: src.to_path_buf(),
                    });
                    self.remove_all(src, false)
                } else {
                    copied
                }
            }
            Err(e) => {
                self.fail(src, &e);
                Ok(())
            }
        };
        if !placed {
            self.undisplace(mark);
        }
        r
    }

    fn copy_entry(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        self.check()?;
        let Some(m) = lstat(src) else {
            self.fail(src, &"it no longer exists");
            return Ok(());
        };
        let mut dst = dst.to_path_buf();
        let mut merged = false;
        if let Some(dm) = lstat(&dst) {
            let same = dm.dev() == m.dev() && dm.ino() == m.ino();
            if same {
                dst = unique_sibling(&dst);
            } else if m.is_dir() && dm.is_dir() {
                merged = true;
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
        if top && !merged {
            self.landed(&dst, true);
        }
        self.item_done(&dst);
        Ok(())
    }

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

    fn move_entry(&mut self, src: &Path, dst: &Path, top: bool) -> Flow {
        self.check()?;
        let Some(m) = lstat(src) else {
            self.fail(src, &"it no longer exists");
            return Ok(());
        };
        let mut dst = dst.to_path_buf();
        if let Some(dm) = lstat(&dst) {
            if dm.dev() == m.dev() && dm.ino() == m.ino() {
                self.item_done(&dst);
                return Ok(());
            }
            if m.is_dir() && dm.is_dir() {
                self.out.irreversible = true;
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
        match rot_sys::fsutil::rename_noreplace(src, &dst) {
            Ok(()) => {
                if top {
                    self.out.created.push(dst.clone());
                }
                self.out.journal.push(Step::Move {
                    from: dst.clone(),
                    to: src.to_path_buf(),
                });
                self.item_done(&dst);
            }
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
                let (i, b) = scan(src, self.cancel);
                self.p.total_items += i;
                self.p.total_bytes += b;
                let (errs, skipped) = (self.out.errors.len(), self.out.skipped);
                let mark = self.out.journal.len();
                self.copy_entry(src, &dst, top)?;

                if self.out.errors.len() == errs && self.out.skipped == skipped {
                    self.out.journal.truncate(mark);
                    self.out.journal.push(Step::Move {
                        from: dst.clone(),
                        to: src.to_path_buf(),
                    });
                    self.remove_all(src, false)?;
                }
            }
            Err(e) => self.fail(src, &e),
        }
        Ok(())
    }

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

    pub fn rename(mut self, from: &Path, to: &Path) -> Outcome {
        if lstat(to).is_some() {
            self.fail(to, &"a file or folder with this name already exists");
        } else {
            match rot_sys::fsutil::rename_noreplace(from, to) {
                Ok(()) => {
                    self.out.created.push(to.to_path_buf());
                    self.out.done += 1;
                }
                Err(e) => self.fail(from, &e),
            }
        }
        self.finish(Ok(()))
    }

    pub fn rename_many(mut self, pairs: &[(PathBuf, PathBuf)]) -> Outcome {
        let r = (|| {
            self.p.total_items = pairs.len() as u64;
            for (from, to) in pairs {
                self.check()?;
                if lstat(to).is_some() {
                    self.fail(to, &"a file or folder with this name already exists");
                    continue;
                }
                match rot_sys::fsutil::rename_noreplace(from, to) {
                    Ok(()) => {
                        self.out.created.push(to.clone());
                        self.item_done(to);
                    }
                    Err(e) => self.fail(from, &e),
                }
            }
            Ok(())
        })();
        self.finish(r)
    }

    pub fn make_file(mut self, path: &Path) -> Outcome {
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(_) => {
                self.out.created.push(path.to_path_buf());
                self.out.done += 1;
            }
            Err(e) => self.fail(path, &e),
        }
        self.finish(Ok(()))
    }

    pub fn link(mut self, targets: &[PathBuf], dir: &Path) -> Outcome {
        for t in targets {
            let name = crate::model::file_name(t).to_string_lossy().into_owned();
            let at = unique_sibling_named(&dir.join(format!("Link to {name}")));
            match std::os::unix::fs::symlink(t, &at) {
                Ok(()) => {
                    self.out.created.push(at);
                    self.out.done += 1;
                }
                Err(e) => self.fail(t, &e),
            }
        }
        self.finish(Ok(()))
    }

    pub fn chmod(mut self, paths: &[PathBuf], set: u32, clear: u32, recursive: bool) -> Outcome {
        let r = (|| {
            for p in paths {
                self.chmod_entry(p, set, clear, recursive)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    fn chmod_entry(&mut self, p: &Path, set: u32, clear: u32, recursive: bool) -> Flow {
        self.check()?;
        let Some(m) = lstat(p) else {
            self.fail(p, &"it no longer exists");
            return Ok(());
        };
        if m.file_type().is_symlink() {
            return Ok(());
        }
        let mode = (m.permissions().mode() & !clear) | set;
        match fs::set_permissions(p, fs::Permissions::from_mode(mode & 0o7777)) {
            Ok(()) => self.item_done(p),
            Err(e) => self.fail(p, &e),
        }
        if recursive && m.is_dir() {
            match fs::read_dir(p) {
                Ok(rd) => {
                    for e in rd.flatten() {
                        self.chmod_entry(&e.path(), set, clear, true)?;
                    }
                }
                Err(e) => self.fail(p, &e),
            }
        }
        Ok(())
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

    pub fn trash(mut self, paths: &[PathBuf]) -> Outcome {
        let r = (|| {
            self.p.total_items = paths.len() as u64;
            for p in paths {
                self.check()?;
                let home = self.home;
                self.trash_one(p, home, self.uid, true)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    fn trash_one(&mut self, p: &Path, home: &TrashDir, uid: u32, count: bool) -> Flow {
        if lstat(p).is_none() {
            self.fail(p, &"it no longer exists");
            return Ok(());
        }
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        };
        let now = fmt::iso_local(fmt::now());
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
            match rot_sys::fsutil::rename_noreplace(&abs, &res.file) {
                Ok(()) => {
                    self.out.journal.push(Step::Restore(Restore {
                        stored: res.file.clone(),
                        info: res.info.clone(),
                        original: abs.clone(),
                    }));
                    if count {
                        self.item_done(p);
                    }
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => {
                    let _ = fs::remove_file(&res.info);
                    self.fail(p, &e);
                    return Ok(());
                }
            }
        }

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
        if removed {
            self.out.journal.push(Step::Restore(Restore {
                stored: res.file,
                info: res.info,
                original: abs,
            }));
        } else {
            discard(&res.file);
            let _ = fs::remove_file(&res.info);
        }
        r
    }

    fn restore_item(&mut self, it: &Restore) -> Flow {
        self.check()?;
        if let Some(parent) = it.original.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            self.fail(&it.original, &e);
            return Ok(());
        }
        let (errs, skipped, created) = (
            self.out.errors.len(),
            self.out.skipped,
            self.out.created.len(),
        );
        let mark = self.out.journal.len();
        self.move_entry(&it.stored, &it.original, true)?;
        let tail = self.out.journal.split_off(mark);
        self.out
            .journal
            .extend(tail.into_iter().filter(|s| matches!(s, Step::Restore(_))));
        let clean = self.out.errors.len() == errs && self.out.skipped == skipped;
        if clean && lstat(&it.stored).is_none() {
            let _ = fs::remove_file(&it.info);
            let at = if self.out.created.len() > created {
                self.out.created.last().cloned()
            } else {
                None
            };
            self.out
                .journal
                .push(Step::Trash(at.unwrap_or_else(|| it.original.clone())));
        }
        Ok(())
    }

    pub fn restore(mut self, items: &[Restore]) -> Outcome {
        let r = (|| {
            self.p.total_items = items.len() as u64;
            for it in items {
                self.restore_item(it)?;
            }
            Ok(())
        })();
        self.finish(r)
    }

    pub fn revert(mut self, steps: &[Step]) -> Outcome {
        let r = (|| {
            self.p.total_items = steps.len() as u64;
            for step in steps {
                self.check()?;
                match step {
                    Step::Trash(p) => {
                        let home = self.home;
                        self.trash_one(p, home, self.uid, true)?;
                    }
                    Step::Restore(it) => self.restore_item(it)?,
                    Step::Move { from, to } => self.move_entry(from, to, true)?,
                }
            }
            Ok(())
        })();
        self.finish(r)
    }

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

            if m.nlink() > 1 && !seen.insert((m.dev(), m.ino())) {
                continue;
            }
            t.bytes += m.len();
        }
    }
    t
}
