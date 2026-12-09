use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rot_sys::inotify::{self as ino, Inotify, parse_events};
use rot_sys::poll::{self, Entry, Interest};

pub const CONFIG: u32 =
    ino::CLOSE_WRITE | ino::MOVED_TO | ino::MOVED_FROM | ino::DELETE | ino::CREATE;

pub const FOLDER: u32 = CONFIG
    | ino::MODIFY
    | ino::ATTRIB
    | ino::DELETE_SELF
    | ino::MOVE_SELF
    | ino::UNMOUNT
    | ino::ONLYDIR;

pub const MAX_DIRS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub dir: PathBuf,

    pub name: Option<OsString>,

    pub mask: u32,
}

impl Event {
    pub fn path(&self) -> PathBuf {
        self.name
            .as_ref()
            .map_or_else(|| self.dir.clone(), |n| self.dir.join(n))
    }

    pub fn is_dir(&self) -> bool {
        self.mask & ino::ISDIR != 0
    }

    pub fn arrived(&self) -> bool {
        self.mask & (ino::CREATE | ino::MOVED_TO) != 0
    }

    pub fn dir_gone(&self) -> bool {
        self.mask & (ino::DELETE_SELF | ino::MOVE_SELF | ino::UNMOUNT) != 0
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Drained {
    pub events: Vec<Event>,

    pub overflow: bool,
}

pub struct Watcher {
    notify: Inotify,
    dirs: HashMap<i32, PathBuf>,
}

impl Watcher {
    pub fn new() -> io::Result<Watcher> {
        Ok(Watcher {
            notify: Inotify::new()?,
            dirs: HashMap::new(),
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.notify.fd()
    }

    pub fn wait(&self, timeout: Option<Duration>) -> io::Result<bool> {
        let mut e = [Entry::new(self.fd(), Interest::Readable)];
        Ok(poll::wait(&mut e, timeout)? > 0)
    }

    pub fn add(&mut self, dir: &Path, mask: u32) -> io::Result<()> {
        if self.dirs.len() >= MAX_DIRS {
            return Err(io::Error::other("too many watched directories"));
        }
        let wd = self.notify.add_watch(dir, mask)?;
        self.dirs.insert(wd, dir.to_path_buf());
        Ok(())
    }

    pub fn watches(&self) -> impl Iterator<Item = &Path> {
        self.dirs.values().map(PathBuf::as_path)
    }

    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    pub fn drain(&mut self) -> Drained {
        let mut out = Drained::default();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = self.notify.read(&mut buf);
            if n == 0 {
                break;
            }
            for raw in parse_events(buf.get(..n).unwrap_or(&[])) {
                if raw.mask & ino::Q_OVERFLOW != 0 {
                    out.overflow = true;
                } else if raw.mask & ino::IGNORED != 0 {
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

pub struct Guard {
    _write_end: OwnedFd,
}

pub struct Stop(OwnedFd);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Woken {
    Ready,

    Timeout,

    Stopped,
}

pub fn guard() -> io::Result<(Guard, Stop)> {
    let (rd, wr) = poll::pipe()?;
    Ok((Guard { _write_end: wr }, Stop(rd)))
}

impl Stop {
    pub fn wait(
        &self,
        fd: BorrowedFd<'_>,
        interest: Interest,
        timeout: Option<Duration>,
    ) -> io::Result<Woken> {
        let mut e = [
            Entry::new(fd, interest),
            Entry::new(self.0.as_fd(), Interest::Readable),
        ];
        poll::wait(&mut e, timeout)?;
        Ok(if e[1].ready() {
            Woken::Stopped
        } else if e[0].ready() {
            Woken::Ready
        } else {
            Woken::Timeout
        })
    }
}

const MOUNT_QUIET: Duration = Duration::from_millis(300);

const MOUNT_MAX: Duration = Duration::from_secs(1);

pub struct MountWatch {
    _guard: Guard,
}

impl MountWatch {
    pub fn spawn(sink: impl Fn() -> bool + Send + 'static) -> io::Result<MountWatch> {
        let table = std::fs::File::open("/proc/self/mountinfo")?;
        let (guard, stop) = guard()?;
        std::thread::Builder::new()
            .name("rot-mounts".into())
            .spawn(move || {
                let mut b = Batcher::new(MOUNT_QUIET, MOUNT_MAX, 0);
                loop {
                    let timeout = b
                        .deadline()
                        .map(|d| d.saturating_duration_since(Instant::now()));
                    match stop.wait(table.as_fd(), Interest::Priority, timeout) {
                        Ok(Woken::Stopped) | Err(_) => return,
                        Ok(Woken::Ready) => b.relist(Instant::now()),
                        Ok(Woken::Timeout) => {}
                    }
                    if b.take_due(Instant::now()).is_some() && !sink() {
                        return;
                    }
                }
            })?;
        Ok(MountWatch { _guard: guard })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub paths: BTreeSet<PathBuf>,

    pub relist: bool,
}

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

    pub fn deadline(&self) -> Option<Instant> {
        let (first, last) = (self.first?, self.last?);
        Some((last + self.quiet).min(first + self.max))
    }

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

    fn write_in_place(path: &Path, bytes: &[u8]) {
        use std::io::Write;
        std::fs::File::create(path)
            .and_then(|mut f| f.write_all(bytes))
            .unwrap();
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn batcher() -> Batcher {
        Batcher::new(ms(50), ms(200), 3)
    }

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
        for (mask, name) in [(ino::CREATE, "new file"), (ino::DELETE_SELF, "")] {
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
        assert_eq!(ev[1].mask, ino::DELETE_SELF);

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

        write_in_place(&dir.join(".rot.toml.tmp"), b"x");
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

        write_in_place(&dir.join("rot.toml"), b"y");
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

        std::fs::remove_dir_all(&dir).unwrap();
        let d = w.drain();
        assert!(d.events.iter().any(Event::dir_gone), "{d:?}");
        assert!(w.is_empty());
        assert!(
            w.add(&dir, CONFIG).is_err(),
            "a missing directory is an error"
        );
    }

    #[test]
    fn a_bind_mount_fires_the_mount_watch() {
        use rot_sys::cancel::CancelToken;
        use rot_sys::process::Cmd;
        use std::sync::mpsc;
        if rot_sys::user::uid() != 0 {
            return;
        }
        let t = Tmp::new();
        let (src, dst) = (t.0.join("src"), t.0.join("dst"));
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(&dst).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = MountWatch::spawn(move || tx.send(()).is_ok()).unwrap();
        let cancel = CancelToken::new();
        let Ok(mount) = Cmd::tool("mount") else {
            return;
        };
        let bind = mount.clone().arg("--bind").arg(&src).arg(&dst);
        if !bind.capture(&cancel).is_ok_and(|f| f.success()) {
            return;
        }
        let fired = rx.recv_timeout(Duration::from_secs(5));
        let _ = Cmd::tool("umount").map(|u| u.arg(&dst).capture(&cancel));
        assert!(fired.is_ok(), "the bind mount was not reported");
    }
}
