use std::path::PathBuf;
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::time::Duration;

use anyhow::Result;
use rot_core::watch::{CONFIG, Watcher};
use rot_ui::Waker;

const POLL: Duration = Duration::from_millis(400);

pub struct DiskChanged(pub PathBuf);

pub fn spawn(waker: &Waker) -> Result<Sender<PathBuf>> {
    let mut watcher = Watcher::new()?;
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let waker = waker.clone();
    std::thread::Builder::new()
        .name("rot-editor-watch".into())
        .spawn(move || {
            loop {
                loop {
                    match rx.try_recv() {
                        Ok(dir) => {
                            let _ = watcher.add(&dir, CONFIG);
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => return,
                    }
                }
                match watcher.wait(Some(POLL)) {
                    Ok(true) => {
                        for e in watcher.drain().events {
                            if e.name.is_some() && !waker.send(DiskChanged(e.path())) {
                                return;
                            }
                        }
                    }
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        })?;
    Ok(tx)
}
