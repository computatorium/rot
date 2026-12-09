//! The one inotify implementation. A [`Watcher`] is an inotify descriptor
//! on a set of directories: the owner polls [`Watcher::fd`] (a calloop
//! source, `poll(2)`) and calls [`Watcher::drain`], which decodes every
//! pending event into [`Event`]s and says whether the kernel queue
//! overflowed. What a change *means* is the caller's policy: the toolkit
//! reloads the appearance on a `.toml` change, Explorer patches its list.
//!
//! [`Batcher`] (pure, tested) folds a stream of changed paths into batches
//! so a program gets one update per burst, not one per event.
//!
//! Directories are watched, not files: editors and `rot theme apply`
//! replace files by rename, which only a directory watch sees. The kernel
//! drops a watch when its directory is deleted or unmounted; the watcher
//! forgets it ([`Watcher::watches`]).

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Files created, written (closed after writing), moved or removed in a
/// directory, and the directory itself going away: what a configuration
/// reload needs.
pub const CONFIG: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_MOVED_TO
    | libc::IN_MOVED_FROM
    | libc::IN_DELETE
    | libc::IN_CREATE;

/// [`CONFIG`] plus in-place modification and attribute changes, and the
/// directory itself moving, vanishing or being unmounted: what a folder
/// view needs.
pub const FOLDER: u32 = CONFIG
    | libc::IN_MODIFY
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_UNMOUNT
    | libc::IN_ONLYDIR;

/// Most directories one watcher holds (below this the kernel's per-user
/// limit is rarely a concern).
pub const MAX_DIRS: usize = 4096;

/// One decoded inotify record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raw {
    pub wd: i32,
    pub mask: u32,
    pub name: Option<OsString>,
}

/// Decode a buffer read from an inotify descriptor.
pub fn parse_events(buf: &[u8]) -> Vec<Raw> {
    const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
    let word = |at: usize| -> [u8; 4] {
        buf.get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .unwrap_or([0; 4])
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i + HEAD <= buf.len() {
        let wd = i32::from_ne_bytes(word(i));
        let mask = u32::from_ne_bytes(word(i + 4));
        let len = u32::from_ne_bytes(word(i + 12)) as usize;
        let end = (i + HEAD + len).min(buf.len());
        let raw = buf.get(i + HEAD..end).unwrap_or(&[]);
        let raw = raw.split(|b| *b == 0).next().unwrap_or(&[]);
        out.push(Raw {
            wd,
            mask,
            name: (!raw.is_empty()).then(|| OsString::from_vec(raw.to_vec())),
        });
        i += HEAD + len;
    }
    out
}

/// Something happened in (or to) a watched directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The watched directory, as it was added.
    pub dir: PathBuf,
    /// The entry inside it; `None` for an event about the directory
    /// itself (deleted, moved, unmounted).
    pub name: Option<OsString>,
    /// The inotify mask (`libc::IN_*`).
    pub mask: u32,
}

impl Event {
    /// The entry's full path; the directory's for a self event.
    pub fn path(&self) -> PathBuf {
        self.name
            .as_ref()
            .map_or_else(|| self.dir.clone(), |n| self.dir.join(n))
    }

    pub fn is_dir(&self) -> bool {
        self.mask & libc::IN_ISDIR != 0
    }

    /// A file or folder appeared (created or moved in).
    pub fn arrived(&self) -> bool {
        self.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0
    }

    /// The watched directory itself moved, vanished or was unmounted.
    pub fn dir_gone(&self) -> bool {
        self.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT) != 0
    }
}

/// Everything one [`Watcher::drain`] read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Drained {
    pub events: Vec<Event>,
    /// The kernel queue overflowed: events were lost, look at everything.
    pub overflow: bool,
}

/// An inotify instance on a set of directories.
pub struct Watcher {
    fd: OwnedFd,
    dirs: HashMap<i32, PathBuf>,
}

impl Watcher {
    pub fn new() -> io::Result<Watcher> {
        // SAFETY: plain syscall; the result is checked.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh, valid descriptor nobody else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        Ok(Watcher {
            fd,
            dirs: HashMap::new(),
        })
    }

    /// The descriptor to wait on; readable when [`Watcher::drain`] has
    /// something.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Watch `dir` for the events in `mask` ([`CONFIG`], [`FOLDER`]).
    /// Watching a directory twice replaces its mask.
    pub fn add(&mut self, dir: &Path, mask: u32) -> io::Result<()> {
        if self.dirs.len() >= MAX_DIRS {
            return Err(io::Error::other("too many watched directories"));
        }
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes())
            .map_err(|_| io::Error::other("path contains a NUL byte"))?;
        // SAFETY: valid descriptor and NUL-terminated path.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), mask) };
        if wd < 0 {
            return Err(io::Error::last_os_error());
        }
        self.dirs.insert(wd, dir.to_path_buf());
        Ok(())
    }

    /// The directories currently watched.
    pub fn watches(&self) -> impl Iterator<Item = &Path> {
        self.dirs.values().map(PathBuf::as_path)
    }

    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    /// Read every pending event. A watch the kernel dropped (its directory
    /// was deleted) leaves the table; its last event is still reported.
    pub fn drain(&mut self) -> Drained {
        let mut out = Drained::default();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            // SAFETY: `buf` is valid for `buf.len()` bytes.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            let Ok(n) = usize::try_from(n) else { break };
            if n == 0 {
                break;
            }
            for raw in parse_events(buf.get(..n).unwrap_or(&[])) {
                if raw.mask & libc::IN_Q_OVERFLOW != 0 {
                    out.overflow = true;
                } else if raw.mask & libc::IN_IGNORED != 0 {
                    self.dirs.remove(&raw.wd);
                } else if let Some(dir) = self.dirs.get(&raw.wd) {
                    out.events.push(Event {
                        dir: dir.clone(),
                        name: raw.name,
                        mask: raw.mask,
                    });
                }
            }
        }
        out
    }
}

/// What changed since the last batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    /// Full paths that were created, removed, renamed or changed; the
    /// receiver stats each to learn which.
    pub paths: BTreeSet<PathBuf>,
    /// Too much happened (or a watched folder itself moved, vanished or was
    /// unmounted, or the kernel queue overflowed): look again at everything.
    pub relist: bool,
}

/// Folds events into batches: a batch is ready once nothing arrived for
/// `quiet`, or `max` after its first event (a long stream still updates
/// the window), and always becomes a relist beyond `limit` paths.
pub struct Batcher {
    pending: Batch,
    first: Option<Instant>,
    last: Option<Instant>,
    quiet: Duration,
    max: Duration,
    limit: usize,
}

impl Batcher {
    pub fn new(quiet: Duration, max: Duration, limit: usize) -> Batcher {
        Batcher {
            pending: Batch::default(),
            first: None,
            last: None,
            quiet,
            max,
            limit,
        }
    }

    fn touch(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    pub fn path(&mut self, path: PathBuf, now: Instant) {
        self.touch(now);
        if self.pending.relist {
            return;
        }
        self.pending.paths.insert(path);
        if self.pending.paths.len() > self.limit {
            self.relist(now);
        }
    }

    pub fn relist(&mut self, now: Instant) {
        self.touch(now);
        self.pending.relist = true;
        self.pending.paths.clear();
    }

    /// When to look again; `None` while nothing is pending.
    pub fn deadline(&self) -> Option<Instant> {
        let (first, last) = (self.first?, self.last?);
        Some((last + self.quiet).min(first + self.max))
    }

    /// The batch, if it is due at `now`.
    pub fn take_due(&mut self, now: Instant) -> Option<Batch> {
        if self.deadline()? > now {
            return None;
        }
        self.first = None;
        self.last = None;
        Some(std::mem::take(&mut self.pending))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn batcher() -> Batcher {
        Batcher::new(ms(50), ms(200), 3)
    }

    /// A fresh directory under the system temp dir, removed on drop.
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Tmp {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "rot-core-watch-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(d: &Drained) -> Vec<String> {
        d.events
            .iter()
            .filter_map(|e| e.name.as_deref())
            .map(|n| n.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_burst_becomes_one_batch_after_a_quiet_moment() {
        let t0 = Instant::now();
        let mut b = batcher();
        assert!(b.deadline().is_none());
        b.path("/d/a".into(), t0);
        b.path("/d/b".into(), t0 + ms(10));
        b.path("/d/a".into(), t0 + ms(20));
        assert!(b.take_due(t0 + ms(60)).is_none(), "still quiet-waiting");
        let batch = b.take_due(t0 + ms(70)).unwrap();
        assert_eq!(batch.paths.len(), 2, "paths are deduplicated");
        assert!(!batch.relist);
        assert!(b.take_due(t0 + ms(500)).is_none(), "nothing left");
        assert!(b.deadline().is_none());
    }

    #[test]
    fn a_steady_stream_is_cut_at_the_maximum_delay() {
        let t0 = Instant::now();
        let mut b = batcher();
        for i in 0..30 {
            b.path(format!("/d/f{}", i % 3).into(), t0 + ms(i * 10));
        }
        // Last event at 290 ms, first at 0: due at first + max = 200 ms.
        assert!(b.take_due(t0 + ms(195)).is_none());
        assert!(b.take_due(t0 + ms(300)).is_some());
    }

    #[test]
    fn too_many_paths_or_an_explicit_relist_turn_into_a_relist() {
        let t0 = Instant::now();
        let mut b = batcher();
        for i in 0..5 {
            b.path(format!("/d/f{i}").into(), t0);
        }
        let batch = b.take_due(t0 + ms(100)).unwrap();
        assert!(batch.relist && batch.paths.is_empty());
        b.relist(t0);
        b.path("/d/late".into(), t0);
        let batch = b.take_due(t0 + ms(100)).unwrap();
        assert!(
            batch.relist && batch.paths.is_empty(),
            "a relist absorbs paths"
        );
    }

    #[test]
    fn records_decode_with_and_without_names() {
        let mut buf = Vec::new();
        for (mask, name) in [(libc::IN_CREATE, "new file"), (libc::IN_DELETE_SELF, "")] {
            let mut padded = name.as_bytes().to_vec();
            if !padded.is_empty() {
                padded.push(0);
                while padded.len() % 8 != 0 {
                    padded.push(0);
                }
            }
            buf.extend(1i32.to_ne_bytes());
            buf.extend(mask.to_ne_bytes());
            buf.extend(0u32.to_ne_bytes());
            buf.extend((padded.len() as u32).to_ne_bytes());
            buf.extend(padded);
        }
        let ev = parse_events(&buf);
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].wd, 1);
        assert_eq!(ev[0].name.as_deref(), Some(OsStr::new("new file")));
        assert_eq!(ev[1].name, None);
        assert_eq!(ev[1].mask, libc::IN_DELETE_SELF);
        // A truncated trailing record is ignored, not misread.
        assert_eq!(
            parse_events(buf.get(..buf.len() - 4).unwrap_or(&[])).len(),
            1
        );
    }

    #[test]
    fn a_real_watch_sees_files_renames_and_the_directory_going_away() {
        let t = Tmp::new();
        let dir = t.0.join("cfg");
        std::fs::create_dir(&dir).unwrap();
        let mut w = Watcher::new().unwrap();
        assert!(w.is_empty());
        w.add(&dir, CONFIG).unwrap();
        assert_eq!(w.watches().collect::<Vec<_>>(), [dir.as_path()]);
        assert_eq!(w.drain(), Drained::default(), "nothing yet");
        // Atomic replace: write a temp file, rename it over rot.toml.
        std::fs::write(dir.join(".rot.toml.tmp"), "x").unwrap();
        std::fs::rename(dir.join(".rot.toml.tmp"), dir.join("rot.toml")).unwrap();
        let d = w.drain();
        assert!(names(&d).contains(&"rot.toml".to_owned()), "{d:?}");
        let moved = d
            .events
            .iter()
            .find(|e| e.name.as_deref() == Some(OsStr::new("rot.toml")))
            .unwrap();
        assert!(moved.arrived() && !moved.is_dir());
        assert_eq!(moved.path(), dir.join("rot.toml"));
        assert_eq!(moved.dir, dir);
        assert!(w.drain().events.is_empty(), "events are consumed");
        // CONFIG does not report in-place modification; FOLDER does.
        std::fs::write(dir.join("rot.toml"), "y").unwrap();
        assert!(
            names(&w.drain()).contains(&"rot.toml".to_owned()),
            "close-write"
        );
        w.add(&dir, FOLDER).unwrap();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("rot.toml"))
            .unwrap();
        std::io::Write::write_all(&mut f, b"z").unwrap();
        assert!(names(&w.drain()).contains(&"rot.toml".to_owned()), "modify");
        drop(f);
        w.drain();
        // Removing the directory reports it once and drops the watch.
        std::fs::remove_dir_all(&dir).unwrap();
        let d = w.drain();
        assert!(d.events.iter().any(Event::dir_gone), "{d:?}");
        assert!(w.is_empty());
        assert!(
            w.add(&dir, CONFIG).is_err(),
            "a missing directory is an error"
        );
    }
}
