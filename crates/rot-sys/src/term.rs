//! The terminal: is a stream one, how wide, and no-echo input.

#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io;
use std::os::fd::{AsFd, AsRawFd};

/// Whether `fd` is a terminal.
pub fn is_tty(fd: &impl AsFd) -> bool {
    // SAFETY: isatty only inspects a descriptor.
    unsafe { libc::isatty(fd.as_fd().as_raw_fd()) == 1 }
}

/// Columns of the terminal on `fd`; `None` when it is not one or reports 0.
pub fn columns(fd: &impl AsFd) -> Option<usize> {
    let mut ws = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCGWINSZ fills the winsize we own.
    if unsafe { libc::ioctl(fd.as_fd().as_raw_fd(), libc::TIOCGWINSZ, &mut ws) } != 0 {
        return None;
    }
    (ws.ws_col > 0).then_some(usize::from(ws.ws_col))
}

/// Terminal input with echo off, until dropped.
pub struct NoEcho {
    fd: i32,
    saved: libc::termios,
}

impl NoEcho {
    /// Turn echo off on `fd`; fails when it is not a terminal.
    pub fn new(fd: &impl AsFd) -> io::Result<NoEcho> {
        let fd = fd.as_fd().as_raw_fd();
        // SAFETY: zeroed termios is a valid out-parameter for tcgetattr.
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `t` is valid for writes.
        if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let saved = t;
        t.c_lflag &= !libc::ECHO;
        // SAFETY: `t` is the attributes read above, with one flag cleared.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(NoEcho { fd, saved })
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        // SAFETY: restores the attributes read in `new`.
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved) };
    }
}
