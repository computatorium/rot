use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rustix::fs::{FlockOperation, flock};

pub const ROT_LOCK: &str = "/run/lock/rot.lock";

pub struct Lock {
    _file: File,
}

impl Lock {
    pub fn try_acquire(path: &Path) -> Result<Lock> {
        let file = open_lock_file(path)?;

        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Lock { _file: file }),
            Err(rustix::io::Errno::WOULDBLOCK) => bail!(
                "another rot operation is running (lock {} is held); wait for it to finish",
                path.display()
            ),
            Err(e) => {
                Err(std::io::Error::from(e)).with_context(|| format!("locking {}", path.display()))
            }
        }
    }

    pub fn acquire_timeout(path: &Path, timeout: Duration) -> Result<Lock> {
        let file = open_lock_file(path)?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("rot-lock".into())
            .spawn(move || {
                let _ = tx.send(
                    flock(&file, FlockOperation::LockExclusive)
                        .map(|()| Lock { _file: file })
                        .map_err(std::io::Error::from),
                );
            })
            .context("starting lock waiter")?;
        match rx.recv_timeout(timeout) {
            Ok(Ok(lock)) => Ok(lock),
            Ok(Err(e)) => Err(e).with_context(|| format!("locking {}", path.display())),
            Err(_) => bail!(
                "another rot operation is running (lock {} is held); wait for it to finish",
                path.display()
            ),
        }
    }
}

fn open_lock_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .open(path)
        .or_else(|_| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
        })
        .with_context(|| format!("opening lock {}", path.display()))
}
