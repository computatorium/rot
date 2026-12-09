//! Serialization of Rot mutations with an advisory `flock`.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, bail};

/// Lock file shared by every `rot` mutation. Created by systemd-tmpfiles
/// (mode 0644) so unprivileged users can lock it read-only.
pub const ROT_LOCK: &str = "/run/lock/rot.lock";

/// An exclusive lock held until dropped.
pub struct Lock {
    _file: File,
}

impl Lock {
    /// Try to take the lock without waiting; explain who holds it otherwise.
    pub fn try_acquire(path: &Path) -> Result<Lock> {
        let file = open_lock_file(path)?;
        // SAFETY: flock on a valid descriptor owned by `file`.
        let r = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if r != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                bail!(
                    "another rot operation is running (lock {} is held); wait for it to finish",
                    path.display()
                );
            }
            return Err(err).with_context(|| format!("locking {}", path.display()));
        }
        Ok(Lock { _file: file })
    }

    /// Take the lock, blocking for at most `timeout`. A waiter that gives up
    /// releases the lock again if it is granted late.
    pub fn acquire_timeout(path: &Path, timeout: Duration) -> Result<Lock> {
        let file = open_lock_file(path)?;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("rot-lock".into())
            .spawn(move || {
                // SAFETY: blocking flock on a valid descriptor owned by `file`.
                let r = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
                let _ = tx.send(if r == 0 {
                    Ok(Lock { _file: file })
                } else {
                    Err(std::io::Error::last_os_error())
                });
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
