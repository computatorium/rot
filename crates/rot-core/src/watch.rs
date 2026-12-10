use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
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

pub fn watch_batched(
    name: &str,
    dirs: &[PathBuf],
    sink: impl Fn(Batch) -> bool + Send + 'static,
) -> io::Result<Guard> {
    let mut notify = Watcher::new()?;
    let mut armed = 0;
    for d in dirs {
        if notify.add(d, FOLDER).is_ok() {
            armed += 1;
        }
    }
    if armed == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no directory could be watched",
        ));
    }
    let (guard, stop) = guard()?;
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let mut b = Batcher::new(Duration::from_millis(80), Duration::from_millis(400), 2000);
            loop {
                let now = Instant::now();
                let timeout = b.deadline().map(|d| d.saturating_duration_since(now));
                match stop.wait(notify.fd(), Interest::Readable, timeout) {
                    Ok(Woken::Stopped) | Err(_) => return,
                    Ok(Woken::Ready) => {
                        let drained = notify.drain();
                        let now = Instant::now();
                        if drained.overflow {
                            b.relist(now);
                        }
                        for e in &drained.events {
                            if e.dir_gone() {
                                b.relist(now);
                            } else if e.name.is_some() && !e.is_dir() {
                                b.path(e.path(), now);
                            }
                        }
                    }
                    Ok(Woken::Timeout) => {}
                }
                if let Some(batch) = b.take_due(Instant::now())
                    && !sink(batch)
                {
                    return;
                }
            }
        })?;
    Ok(guard)
}

pub fn relevant_name(name: &OsStr) -> bool {
    let n = name.to_string_lossy();
    n.ends_with(".toml") || n == "schemes.json"
}

pub fn config_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(user) = crate::config::user_path()
        && let Some(d) = user.parent()
    {
        dirs.push(d.to_path_buf());
    }
    if let Some(d) = Path::new(crate::config::MACHINE_PATH).parent() {
        dirs.push(d.to_path_buf());
    }
    let themes = crate::appearance::themes_dir();
    dirs.push(themes.join("palettes"));
    dirs.push(themes);
    dirs
}

pub struct ConfigWatcher {
    inner: Watcher,
    wanted: Vec<PathBuf>,
    armed: HashSet<PathBuf>,
}

impl ConfigWatcher {
    pub fn new(dirs: Vec<PathBuf>) -> io::Result<ConfigWatcher> {
        let mut w = ConfigWatcher {
            inner: Watcher::new()?,
            wanted: dirs,
            armed: HashSet::new(),
        };
        w.arm();
        Ok(w)
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.inner.fd()
    }

    fn arm(&mut self) -> bool {
        let mut new = false;
        for d in self.wanted.clone() {
            if self.armed.contains(&d) {
                continue;
            }
            if d.is_dir() {
                if self.inner.add(&d, CONFIG).is_ok() {
                    self.armed.insert(d);
                    new = true;
                }
            } else if let Some(a) = d.ancestors().skip(1).find(|a| a.is_dir()) {
                let _ = self.inner.add(a, CONFIG);
            }
        }
        new
    }

    pub fn drain(&mut self) -> Vec<String> {
        let Drained { events, overflow } = self.inner.drain();
        let mut changed: Vec<String> = Vec::new();
        let mut note = |n: String| {
            if !changed.contains(&n) {
                changed.push(n);
            }
        };
        for name in events.iter().filter_map(|e| e.name.as_deref()) {
            if relevant_name(name) {
                note(name.to_string_lossy().into_owned());
            }
        }

        if self.arm() || overflow {
            note("rot.toml".into());
        }
        changed
    }
}
