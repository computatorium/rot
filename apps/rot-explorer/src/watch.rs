//! Live updates: one inotify watch on the folder shown, its events folded
//! into batches by [`Batcher`] (pure, tested) so the UI gets one update per
//! burst, not one per event.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What changed since the last batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    /// Names inside the folder that were created, removed, renamed or
    /// changed; the receiver stats each to learn which.
    pub names: BTreeSet<OsString>,
    /// Too much happened (or the folder itself moved, vanished or was
    /// unmounted, or the kernel queue overflowed): list it again.
    pub relist: bool,
}

/// Folds events into batches: a batch is ready once nothing arrived for
/// `quiet`, or `max` after its first event (a long stream still updates
/// the window), and always becomes a relist beyond `limit` names.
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

    pub fn name(&mut self, name: OsString, now: Instant) {
        self.touch(now);
        if self.pending.relist {
            return;
        }
        self.pending.names.insert(name);
        if self.pending.names.len() > self.limit {
            self.relist(now);
        }
    }

    pub fn relist(&mut self, now: Instant) {
        self.touch(now);
        self.pending.relist = true;
        self.pending.names.clear();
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

/// One decoded inotify record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raw {
    pub mask: u32,
    pub name: Option<OsString>,
}

/// Decode a buffer read from an inotify descriptor.
pub fn parse_events(buf: &[u8]) -> Vec<Raw> {
    const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
    let mut out = Vec::new();
    let mut i = 0;
    while i + HEAD <= buf.len() {
        let mask = u32::from_ne_bytes(buf[i + 4..i + 8].try_into().unwrap_or([0; 4]));
        let len = u32::from_ne_bytes(buf[i + 12..i + 16].try_into().unwrap_or([0; 4])) as usize;
        let end = (i + HEAD + len).min(buf.len());
        let raw = &buf[i + HEAD..end];
        let raw = raw.split(|b| *b == 0).next().unwrap_or(&[]);
        out.push(Raw {
            mask,
            name: (!raw.is_empty()).then(|| OsString::from_vec(raw.to_vec())),
        });
        i += HEAD + len;
    }
    out
}

/// Feed decoded events to the batcher.
pub fn fold(events: Vec<Raw>, b: &mut Batcher, now: Instant) {
    for e in events {
        if e.mask
            & (libc::IN_Q_OVERFLOW | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT)
            != 0
        {
            b.relist(now);
        } else if let Some(n) = e.name {
            b.name(n, now);
        }
    }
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

fn inotify(dir: &Path) -> io::Result<OwnedFd> {
    // SAFETY: plain syscall; the result is checked.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a fresh descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("path contains a NUL byte"))?;
    // SAFETY: `c` is a valid C string for the duration of the call.
    if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), c.as_ptr(), WATCH_MASK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

fn read_all(fd: RawFd, out: &mut Vec<Raw>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        // SAFETY: `buf` is valid for `buf.len()` bytes.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return;
        }
        out.extend(parse_events(&buf[..n as usize]));
    }
}

/// Watch `dir`; `sink` runs on the watch thread for every due batch and
/// returns false to stop (the window is gone).
pub fn watch(dir: PathBuf, sink: impl Fn(Batch) -> bool + Send + 'static) -> io::Result<Watcher> {
    let ino = inotify(&dir)?;
    let (rd, wr) = pipe()?;
    std::thread::Builder::new()
        .name("explorer-watch".into())
        .spawn(move || {
            let mut b = Batcher::new(Duration::from_millis(60), Duration::from_millis(300), 2000);
            loop {
                let now = Instant::now();
                let timeout = b.deadline().map_or(-1, |d| {
                    d.saturating_duration_since(now).as_millis().min(60_000) as i32 + 1
                });
                let mut fds = [
                    libc::pollfd {
                        fd: ino.as_raw_fd(),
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
                    read_all(ino.as_raw_fd(), &mut ev);
                    fold(ev, &mut b, Instant::now());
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
    use crate::model::testutil::Tmp;
    use std::sync::mpsc;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn batcher() -> Batcher {
        Batcher::new(ms(50), ms(200), 3)
    }

    #[test]
    fn a_burst_becomes_one_batch_after_a_quiet_moment() {
        let t0 = Instant::now();
        let mut b = batcher();
        assert!(b.deadline().is_none());
        b.name("a".into(), t0);
        b.name("b".into(), t0 + ms(10));
        b.name("a".into(), t0 + ms(20));
        assert!(
            b.take_due(t0 + ms(60)).is_none(),
            "still within the quiet window"
        );
        let batch = b.take_due(t0 + ms(70)).unwrap();
        assert_eq!(batch.names.len(), 2, "names are deduplicated");
        assert!(!batch.relist);
        assert!(b.take_due(t0 + ms(500)).is_none(), "nothing left");
        assert!(b.deadline().is_none());
    }

    #[test]
    fn a_steady_stream_is_cut_at_the_maximum_delay() {
        let t0 = Instant::now();
        let mut b = batcher();
        for i in 0..30 {
            b.name(format!("f{}", i % 3).into(), t0 + ms(i * 10));
        }
        // Last event at 290 ms, first at 0: due at first + max = 200 ms.
        assert!(b.take_due(t0 + ms(195)).is_none());
        assert!(b.take_due(t0 + ms(300)).is_some());
    }

    #[test]
    fn too_many_names_or_an_overflow_turn_into_a_relist() {
        let t0 = Instant::now();
        let mut b = batcher();
        for i in 0..5 {
            b.name(format!("f{i}").into(), t0);
        }
        let batch = b.take_due(t0 + ms(100)).unwrap();
        assert!(batch.relist && batch.names.is_empty());
        fold(
            vec![Raw {
                mask: libc::IN_Q_OVERFLOW,
                name: None,
            }],
            &mut b,
            t0,
        );
        assert!(b.take_due(t0 + ms(100)).unwrap().relist);
        fold(
            vec![Raw {
                mask: libc::IN_DELETE_SELF,
                name: None,
            }],
            &mut b,
            t0,
        );
        assert!(b.take_due(t0 + ms(100)).unwrap().relist);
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
        assert_eq!(
            ev[0].name.as_deref(),
            Some(std::ffi::OsStr::new("new file"))
        );
        assert_eq!(ev[1].name, None);
        assert_eq!(ev[1].mask, libc::IN_DELETE_SELF);
    }

    #[test]
    fn the_watch_thread_reports_a_created_file_in_a_temp_dir() {
        let t = Tmp::new();
        let (tx, rx) = mpsc::channel();
        let w = watch(t.path().to_path_buf(), move |b| tx.send(b).is_ok()).unwrap();
        t.file("hello", "x");
        let b = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(b.names.contains(std::ffi::OsStr::new("hello")) || b.relist);
        drop(w);
    }
}
