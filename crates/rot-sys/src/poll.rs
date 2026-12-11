#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interest {
    Readable,

    Priority,

    Writable,
}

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

    pub fn ready(&self) -> bool {
        self.ready
    }
}

pub fn wait(entries: &mut [Entry<'_>], timeout: Option<Duration>) -> io::Result<usize> {
    let mut fds: Vec<libc::pollfd> = entries
        .iter()
        .map(|e| libc::pollfd {
            fd: e.fd.as_raw_fd(),
            events: match e.interest {
                Interest::Readable => libc::POLLIN,
                Interest::Priority => libc::POLLPRI,
                Interest::Writable => libc::POLLOUT,
            },
            revents: 0,
        })
        .collect();

    let ms = timeout.map_or(-1, |d| {
        i32::try_from(d.as_millis().saturating_add(1)).unwrap_or(i32::MAX)
    });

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

pub fn set_nonblocking(fd: BorrowedFd<'_>) -> io::Result<()> {
    let raw = fd.as_raw_fd();
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];

    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}
