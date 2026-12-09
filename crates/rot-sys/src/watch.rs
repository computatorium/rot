//! Live updates: inotify watches on a few folders (optionally a bounded
//! number of levels below them), events folded into batches by [`Batcher`]
//! (pure, tested) so a program gets one update per burst, not one per event.
//! Used by Explorer (folder shown) and by every viewer that reloads a file
//! changed on disk.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

const WATCH_MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_MODIFY
    | libc::IN_ATTRIB
    | libc::IN_CLOSE_WRITE
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_UNMOUNT
    | libc::IN_ONLYDIR;

/// Most directories one [`watch`] registers (below this the kernel's
/// per-user limit is rarely a concern; beyond it deeper folders are not
/// followed).
const MAX_DIRS: usize = 4096;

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

/// A watched directory: where it is, how many levels may still be added
/// below it, and whether it is one the caller named.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dir {
    path: PathBuf,
    depth: usize,
    root: bool,
}

/// What one record means for the batch. Returns the subdirectory to start
/// watching, if the record created one within the depth limit.
fn fold_one(e: Raw, dirs: &HashMap<i32, Dir>, b: &mut Batcher, now: Instant) -> Option<PathBuf> {
    if e.mask & libc::IN_Q_OVERFLOW != 0 {
        b.relist(now);
        return None;
    }
    let dir = dirs.get(&e.wd)?;
    if e.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT) != 0 {
        // A folder below the roots is reported by its parent; a root that
        // went away leaves nothing to patch.
        if dir.root {
            b.relist(now);
        }
        return None;
    }
    let name = e.name?;
    let path = dir.path.join(name);
    let is_dir = e.mask & libc::IN_ISDIR != 0;
    let arrived = e.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0;
    b.path(path.clone(), now);
    (is_dir && arrived && dir.depth > 0).then_some(path)
}

/// Keeps the watch thread alive; dropping it stops the thread.
pub struct Watcher {
    _stop: OwnedFd,
}

fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` has room for the two descriptors pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 returned two fresh descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn inotify_fd() -> io::Result<OwnedFd> {
    // SAFETY: plain syscall; the result is checked.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn add_watch(fd: &OwnedFd, dir: &Path) -> io::Result<i32> {
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("path contains a NUL byte"))?;
    // SAFETY: `c` is a valid C string for the duration of the call.
    let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), WATCH_MASK) };
    if wd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(wd)
}

/// The set of registered directories.
struct Registry {
    fd: OwnedFd,
    dirs: HashMap<i32, Dir>,
}

impl Registry {
    /// Watch `path` and, `depth` levels down, its subdirectories (symbolic
    /// links are not followed). Only the named roots report an error.
    fn add_tree(&mut self, path: &Path, depth: usize, root: bool) -> io::Result<()> {
        if self.dirs.len() >= MAX_DIRS {
            return Ok(());
        }
        let wd = add_watch(&self.fd, path)?;
        self.dirs.insert(
            wd,
            Dir {
                path: path.to_path_buf(),
                depth,
                root,
            },
        );
        if depth == 0 {
            return Ok(());
        }
        let Ok(rd) = std::fs::read_dir(path) else {
            return Ok(());
        };
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                // A folder that vanished or cannot be read is skipped.
                let _ = self.add_tree(&e.path(), depth - 1, false);
            }
        }
        Ok(())
    }

    fn read(&self, out: &mut Vec<Raw>) {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            // SAFETY: `buf` is valid for `buf.len()` bytes.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return;
            }
            out.extend(parse_events(buf.get(..n as usize).unwrap_or(&[])));
        }
    }

    fn fold(&mut self, events: Vec<Raw>, b: &mut Batcher, now: Instant) {
        for e in events {
            // A watch the kernel dropped (folder deleted) leaves the table.
            if e.mask & libc::IN_IGNORED != 0 {
                self.dirs.remove(&e.wd);
                continue;
            }
            let depth = self.dirs.get(&e.wd).map_or(0, |d| d.depth);
            if let Some(new) = fold_one(e, &self.dirs, b, now) {
                let _ = self.add_tree(&new, depth.saturating_sub(1), false);
            }
        }
    }
}

/// Watch `dirs` and the folders up to `recursive_depth` levels below them
/// (0: just `dirs`); `sink` runs on the watch thread for every due batch
/// and returns false to stop (the window is gone). Fails when none of
/// `dirs` can be watched (missing, not a directory, no permission, kernel
/// limit): the caller says so and carries on without live updates.
pub fn watch(
    dirs: Vec<PathBuf>,
    recursive_depth: usize,
    sink: impl Fn(Batch) -> bool + Send + 'static,
) -> io::Result<Watcher> {
    let mut reg = Registry {
        fd: inotify_fd()?,
        dirs: HashMap::new(),
    };
    let mut first_err = None;
    for d in &dirs {
        if let Err(e) = reg.add_tree(d, recursive_depth, true) {
            first_err.get_or_insert(e);
        }
    }
    if reg.dirs.is_empty() {
        return Err(first_err.unwrap_or_else(|| io::Error::other("nothing to watch")));
    }
    let (rd, wr) = pipe()?;
    std::thread::Builder::new()
        .name("rot-watch".into())
        .spawn(move || {
            let mut b = Batcher::new(Duration::from_millis(60), Duration::from_millis(300), 2000);
            loop {
                let now = Instant::now();
                let timeout = b.deadline().map_or(-1, |d| {
                    d.saturating_duration_since(now).as_millis().min(60_000) as i32 + 1
                });
                let mut fds = [
                    libc::pollfd {
                        fd: reg.fd.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: rd.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: `fds` is a valid array of two pollfd.
                let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
                if r < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return;
                }
                // The write end closed (or wrote): the Watcher is gone.
                if fds[1].revents != 0 {
                    return;
                }
                if fds[0].revents & libc::POLLIN != 0 {
                    let mut ev = Vec::new();
                    reg.read(&mut ev);
                    reg.fold(ev, &mut b, Instant::now());
                }
                if let Some(batch) = b.take_due(Instant::now())
                    && !sink(batch)
                {
                    return;
                }
            }
        })?;
    Ok(Watcher { _stop: wr })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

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
                "rot-sys-watch-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).expect("temp dir");
            Tmp(p)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn rec(wd: i32, mask: u32, name: Option<&str>) -> Raw {
        Raw {
            wd,
            mask,
            name: name.map(OsString::from),
        }
    }

    fn root(depth: usize) -> HashMap<i32, Dir> {
        HashMap::from([(
            1,
            Dir {
                path: "/d".into(),
                depth,
                root: true,
            },
        )])
    }

    #[test]
    fn a_burst_becomes_one_batch_after_a_quiet_moment() {
        let t0 = Instant::now();
        let mut b = batcher();
        assert!(b.deadline().is_none());
        b.path("/d/a".into(), t0);
        b.path("/d/b".into(), t0 + ms(10));
        b.path("/d/a".into(), t0 + ms(20));
        assert!(
            b.take_due(t0 + ms(60)).is_none(),
            "still within the quiet window"
        );
        let batch = b.take_due(t0 + ms(70)).expect("due");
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
    fn too_many_paths_or_an_overflow_turn_into_a_relist() {
        let t0 = Instant::now();
        let mut b = batcher();
        for i in 0..5 {
            b.path(format!("/d/f{i}").into(), t0);
        }
        let batch = b.take_due(t0 + ms(100)).expect("due");
        assert!(batch.relist && batch.paths.is_empty());
        let dirs = root(0);
        fold_one(rec(-1, libc::IN_Q_OVERFLOW, None), &dirs, &mut b, t0);
        assert!(b.take_due(t0 + ms(100)).expect("due").relist);
        fold_one(rec(1, libc::IN_DELETE_SELF, None), &dirs, &mut b, t0);
        assert!(b.take_due(t0 + ms(100)).expect("due").relist);
    }

    #[test]
    fn a_subfolder_going_away_is_left_to_its_parent() {
        let t0 = Instant::now();
        let mut b = batcher();
        let dirs = HashMap::from([(
            7,
            Dir {
                path: "/d/sub".into(),
                depth: 0,
                root: false,
            },
        )]);
        assert!(fold_one(rec(7, libc::IN_DELETE_SELF, None), &dirs, &mut b, t0).is_none());
        assert!(b.take_due(t0 + ms(100)).is_none(), "no relist, no path");
    }

    #[test]
    fn a_new_folder_is_followed_only_within_the_depth() {
        let t0 = Instant::now();
        let mut b = batcher();
        let made = rec(1, libc::IN_CREATE | libc::IN_ISDIR, Some("n"));
        assert_eq!(
            fold_one(made.clone(), &root(1), &mut b, t0),
            Some(PathBuf::from("/d/n"))
        );
        assert_eq!(fold_one(made, &root(0), &mut b, t0), None);
        let file = rec(1, libc::IN_CREATE, Some("f"));
        assert_eq!(fold_one(file, &root(1), &mut b, t0), None);
        let batch = b.take_due(t0 + ms(100)).expect("due");
        assert!(batch.paths.contains(Path::new("/d/f")));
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
        assert_eq!(
            ev[0].name.as_deref(),
            Some(std::ffi::OsStr::new("new file"))
        );
        assert_eq!(ev[1].name, None);
        assert_eq!(ev[1].mask, libc::IN_DELETE_SELF);
    }

    #[test]
    fn the_watch_thread_reports_files_in_the_folder_and_one_level_below() {
        let t = Tmp::new();
        std::fs::create_dir(t.0.join("sub")).expect("mkdir");
        let (tx, rx) = mpsc::channel();
        let w = watch(vec![t.0.clone()], 1, move |b| tx.send(b).is_ok()).expect("watch");
        std::fs::write(t.0.join("hello"), "x").expect("write");
        std::fs::write(t.0.join("sub/deep"), "x").expect("write");
        let mut seen = BTreeSet::new();
        while let Ok(b) = rx.recv_timeout(Duration::from_secs(5)) {
            seen.extend(b.paths);
            if seen.contains(&t.0.join("hello")) && seen.contains(&t.0.join("sub/deep")) {
                break;
            }
        }
        assert!(seen.contains(&t.0.join("hello")));
        assert!(seen.contains(&t.0.join("sub/deep")));
        drop(w);
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        assert!(watch(vec!["/nonexistent/rot".into()], 0, |_| true).is_err());
        assert!(watch(Vec::new(), 0, |_| true).is_err());
    }
}
