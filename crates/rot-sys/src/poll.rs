//! Waiting on descriptors, and pipes.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

/// What to wait for on a descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interest {
    /// Data to read, or the other end closed.
    Readable,
    /// A change the kernel signals on a procfs file (`POLLPRI`).
    Priority,
}

/// One descriptor in a [`wait`].
pub struct Entry<'a> {
    fd: BorrowedFd<'a>,
    interest: Interest,
    ready: bool,
}

impl<'a> Entry<'a> {
    pub fn new(fd: BorrowedFd<'a>, interest: Interest) -> Entry<'a> {
        Entry {
            fd,
            interest,
            ready: false,
        }
    }

    /// After [`wait`]: the descriptor has something to report (the awaited
    /// event, an error or a hangup).
    pub fn ready(&self) -> bool {
        self.ready
    }
}

/// Block until one of `entries` is ready or `timeout` passes (`None`: no
/// limit). Returns how many are ready; an interrupted wait returns 0.
pub fn wait(entries: &mut [Entry<'_>], timeout: Option<Duration>) -> io::Result<usize> {
    let mut fds: Vec<libc::pollfd> = entries
        .iter()
        .map(|e| libc::pollfd {
            fd: e.fd.as_raw_fd(),
            events: match e.interest {
                Interest::Readable => libc::POLLIN,
                Interest::Priority => libc::POLLPRI,
            },
            revents: 0,
        })
        .collect();
    // Rounded up so a short deadline does not spin.
    let ms = timeout.map_or(-1, |d| {
        i32::try_from(d.as_millis().saturating_add(1)).unwrap_or(i32::MAX)
    });
    // SAFETY: `fds` is a valid array of `fds.len()` pollfd.
    let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
    if r < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::Interrupted {
            Ok(0)
        } else {
            Err(e)
        };
    }
    for (e, p) in entries.iter_mut().zip(&fds) {
        e.ready = p.revents != 0;
    }
    Ok(r as usize)
}

/// A close-on-exec pipe: `(read end, write end)`.
pub fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `fds` has room for the two descriptors pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 returned two fresh descriptors that nothing else owns.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[test]
    fn a_pipe_is_ready_once_the_writer_closes() {
        let (rd, wr) = pipe().unwrap();
        let mut e = [Entry::new(rd.as_fd(), Interest::Readable)];
        assert_eq!(wait(&mut e, Some(Duration::ZERO)).unwrap(), 0);
        assert!(!e[0].ready());
        drop(wr);
        assert_eq!(wait(&mut e, None).unwrap(), 1);
        assert!(e[0].ready());
    }
}
