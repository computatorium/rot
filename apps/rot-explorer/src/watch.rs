//! Explorer's folder policy on the one inotify implementation
//! (`rot_core::watch`): watch the folder shown, and optionally a bounded
//! number of levels below it, on a thread that folds events into batches
//! ([`Batcher`]) so the window gets one update per burst. A folder that
//! itself moves, vanishes or is unmounted, or a lost event queue, becomes a
//! relist.

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rot_core::watch::{self, Batch, Batcher, Drained, Event};

/// Keeps the watch thread alive; dropping it stops the thread.
pub struct Watcher {
    _stop: OwnedFd,
}

/// A watched folder: how many levels may still be added below it, and
/// whether it is one the caller named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Dir {
    depth: usize,
    root: bool,
}

/// What one event means for the batch. Returns the subfolder to start
/// watching, if the event created one within the depth limit.
fn fold_one(
    e: &Event,
    tree: &mut HashMap<PathBuf, Dir>,
    b: &mut Batcher,
    now: Instant,
) -> Option<(PathBuf, usize)> {
    let dir = *tree.get(&e.dir)?;
    if e.dir_gone() {
        // A folder below the roots is reported by its parent; a root that
        // went away leaves nothing to patch.
        if dir.root {
            b.relist(now);
        }
        tree.remove(&e.dir);
        return None;
    }
    e.name.as_ref()?;
    let path = e.path();
    b.path(path.clone(), now);
    (e.is_dir() && e.arrived() && dir.depth > 0).then(|| (path, dir.depth - 1))
}

/// The inotify descriptor and the folders it watches.
struct Folders {
    notify: watch::Watcher,
    tree: HashMap<PathBuf, Dir>,
}

impl Folders {
    /// Watch `path` and, `depth` levels down, its subfolders (symbolic
    /// links are not followed). Only the named roots report an error.
    fn add_tree(&mut self, path: &Path, depth: usize, root: bool) -> io::Result<()> {
        self.notify.add(path, watch::FOLDER)?;
        self.tree.insert(path.to_path_buf(), Dir { depth, root });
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

    fn fold(&mut self, drained: Drained, b: &mut Batcher, now: Instant) {
        if drained.overflow {
            b.relist(now);
        }
        for e in &drained.events {
            if let Some((new, depth)) = fold_one(e, &mut self.tree, b, now) {
                let _ = self.add_tree(&new, depth, false);
            }
        }
    }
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
    let mut folders = Folders {
        notify: watch::Watcher::new()?,
        tree: HashMap::new(),
    };
    let mut first_err = None;
    for d in &dirs {
        if let Err(e) = folders.add_tree(d, recursive_depth, true) {
            first_err.get_or_insert(e);
        }
    }
    if folders.notify.is_empty() {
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
                    i32::try_from(d.saturating_duration_since(now).as_millis().min(60_000))
                        .unwrap_or(60_000)
                        + 1
                });
                let mut fds = [
                    libc::pollfd {
                        fd: folders.notify.fd().as_raw_fd(),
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
                if fds.get(1).is_none_or(|p| p.revents != 0) {
                    return;
                }
                if fds.first().is_some_and(|p| p.revents & libc::POLLIN != 0) {
                    let drained = folders.notify.drain();
                    folders.fold(drained, &mut b, Instant::now());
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
    use std::collections::BTreeSet;
    use std::ffi::OsString;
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
                "rot-explorer-watch-{}-{}",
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

    fn event(dir: &str, mask: u32, name: Option<&str>) -> Event {
        Event {
            dir: dir.into(),
            mask,
            name: name.map(OsString::from),
        }
    }

    fn root(depth: usize) -> HashMap<PathBuf, Dir> {
        HashMap::from([("/d".into(), Dir { depth, root: true })])
    }

    #[test]
    fn an_overflow_or_a_root_going_away_is_a_relist() {
        let t0 = Instant::now();
        let mut b = batcher();
        let mut f = Folders {
            notify: watch::Watcher::new().unwrap(),
            tree: root(0),
        };
        f.fold(
            Drained {
                events: Vec::new(),
                overflow: true,
            },
            &mut b,
            t0,
        );
        assert!(b.take_due(t0 + ms(100)).unwrap().relist);
        let mut tree = root(0);
        fold_one(
            &event("/d", libc::IN_DELETE_SELF, None),
            &mut tree,
            &mut b,
            t0,
        );
        assert!(b.take_due(t0 + ms(100)).unwrap().relist);
        assert!(tree.is_empty(), "the folder is forgotten");
    }

    #[test]
    fn a_subfolder_going_away_is_left_to_its_parent() {
        let t0 = Instant::now();
        let mut b = batcher();
        let mut tree = HashMap::from([(
            PathBuf::from("/d/sub"),
            Dir {
                depth: 0,
                root: false,
            },
        )]);
        let e = event("/d/sub", libc::IN_DELETE_SELF, None);
        assert!(fold_one(&e, &mut tree, &mut b, t0).is_none());
        assert!(b.take_due(t0 + ms(100)).is_none(), "no relist, no path");
    }

    #[test]
    fn a_new_folder_is_followed_only_within_the_depth() {
        let t0 = Instant::now();
        let mut b = batcher();
        let made = event("/d", libc::IN_CREATE | libc::IN_ISDIR, Some("n"));
        assert_eq!(
            fold_one(&made, &mut root(2), &mut b, t0),
            Some((PathBuf::from("/d/n"), 1))
        );
        assert_eq!(fold_one(&made, &mut root(0), &mut b, t0), None);
        let file = event("/d", libc::IN_CREATE, Some("f"));
        assert_eq!(fold_one(&file, &mut root(1), &mut b, t0), None);
        let batch = b.take_due(t0 + ms(100)).unwrap();
        assert!(batch.paths.contains(Path::new("/d/f")));
        // An event from a folder that is no longer watched is ignored.
        let stray = event("/gone", libc::IN_CREATE, Some("x"));
        assert_eq!(fold_one(&stray, &mut root(1), &mut b, t0), None);
        assert!(b.take_due(t0 + ms(100)).is_none());
    }

    #[test]
    fn the_watch_thread_reports_files_in_the_folder_and_one_level_below() {
        let t = Tmp::new();
        std::fs::create_dir(t.0.join("sub")).unwrap();
        let (tx, rx) = mpsc::channel();
        let w = watch(vec![t.0.clone()], 1, move |b| tx.send(b).is_ok()).unwrap();
        std::fs::write(t.0.join("hello"), "x").unwrap();
        std::fs::write(t.0.join("sub/deep"), "x").unwrap();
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
