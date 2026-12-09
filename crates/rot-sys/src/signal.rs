//! Signals: delivery through a pidfd, and the process's SIGPIPE disposition.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// A signal Rot sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
    Stop,
    Cont,
}

impl Signal {
    fn number(self) -> i32 {
        match self {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
            Signal::Stop => libc::SIGSTOP,
            Signal::Cont => libc::SIGCONT,
        }
    }
}

/// A handle on one process: it keeps naming that process even if its pid is
/// reused, so a check made through `/proc/<pid>` after [`Pidfd::open`] and a
/// [`Pidfd::send`] concern the same process.
pub struct Pidfd(OwnedFd);

impl Pidfd {
    /// Open a handle on `pid`. Refuses 0 and pids the kernel would read as a
    /// process group.
    pub fn open(pid: u32) -> io::Result<Pidfd> {
        let pid = i32::try_from(pid)
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a process id"))?;
        // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh descriptor that nothing else owns.
        Ok(Pidfd(unsafe { OwnedFd::from_raw_fd(fd as i32) }))
    }

    /// Deliver `signal` to the process.
    pub fn send(&self, signal: Signal) -> io::Result<()> {
        // SAFETY: pidfd_send_signal on an owned pidfd with a valid signal and
        // no siginfo.
        let r = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal.number(),
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if r == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// Signal `pid` through a pidfd.
pub fn send(pid: u32, signal: Signal) -> io::Result<()> {
    Pidfd::open(pid)?.send(signal)
}

/// Make a write to a closed pipe end the process, like other Unix tools,
/// instead of failing with an I/O error. Call before any thread starts.
pub fn default_sigpipe() {
    // SAFETY: SIG_DFL is always a valid disposition.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pids_the_kernel_would_read_as_groups_are_refused() {
        assert!(Pidfd::open(0).is_err());
        assert!(Pidfd::open(u32::MAX).is_err());
    }
}
