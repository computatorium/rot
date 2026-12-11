use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec};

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
    let mut fds: Vec<PollFd<'_>> = entries
        .iter()
        .map(|e| {
            PollFd::from_borrowed_fd(
                e.fd,
                match e.interest {
                    Interest::Readable => PollFlags::IN,
                    Interest::Priority => PollFlags::PRI,
                    Interest::Writable => PollFlags::OUT,
                },
            )
        })
        .collect();
    let limit = timeout.map(|d| {
        let d = d.saturating_add(Duration::from_millis(1));
        Timespec {
            tv_sec: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(d.subsec_nanos()),
        }
    });
    let n = match rustix::event::poll(&mut fds, limit.as_ref()) {
        Ok(n) => n,
        Err(rustix::io::Errno::INTR) => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    for (e, p) in entries.iter_mut().zip(&fds) {
        e.ready = !p.revents().is_empty();
    }
    Ok(n)
}

pub fn set_nonblocking(fd: BorrowedFd<'_>) -> io::Result<()> {
    let flags = rustix::fs::fcntl_getfl(fd)?;
    Ok(rustix::fs::fcntl_setfl(
        fd,
        flags | rustix::fs::OFlags::NONBLOCK,
    )?)
}

pub fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    Ok(rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?)
}
