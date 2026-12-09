//! Explorer's folder policy on the one inotify implementation
//! (`rot_core::watch`): watch the folder shown, and optionally a bounded
//! number of levels below it, on a thread that folds events into batches
//! ([`Batcher`]) so the window gets one update per burst. A folder that
//! itself moves, vanishes or is unmounted, or a lost event queue, becomes a
//! relist.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rot_core::watch::{self, Batch, Batcher, Drained, Event, Guard, Woken};
use rot_sys::poll::Interest;

/// Keeps the watch thread alive; dropping it stops the thread.
pub struct Watcher {
    _guard: Guard,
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
    let (guard, stop) = watch::guard()?;
    std::thread::Builder::new()
        .name("rot-watch".into())
        .spawn(move || {
            let mut b = Batcher::new(Duration::from_millis(60), Duration::from_millis(300), 2000);
            loop {
                let now = Instant::now();
                let timeout = b.deadline().map(|d| d.saturating_duration_since(now));
                match stop.wait(folders.notify.fd(), Interest::Readable, timeout) {
                    Ok(Woken::Stopped) | Err(_) => return,
                    Ok(Woken::Ready) => {
                        let drained = folders.notify.drain();
                        folders.fold(drained, &mut b, Instant::now());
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
    Ok(Watcher { _guard: guard })
}

