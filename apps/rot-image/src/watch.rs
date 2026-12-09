use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use rot_core::watch::{self, Batch, Batcher, Guard, Woken};
use rot_sys::poll::Interest;

pub struct Watcher {
    _guard: Guard,
}

pub fn watch(dir: &Path, sink: impl Fn(Batch) -> bool + Send + 'static) -> io::Result<Watcher> {
    let mut notify = watch::Watcher::new()?;
    notify.add(dir, watch::FOLDER)?;
    let (guard, stop) = watch::guard()?;
    std::thread::Builder::new()
        .name("rot-image-watch".into())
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
    Ok(Watcher { _guard: guard })
}
