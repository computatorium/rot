#![allow(unsafe_code, reason = "libc calls behind this module's safe API")]

use std::io;
use std::os::fd::{AsFd, AsRawFd};

pub fn is_tty(fd: &impl AsFd) -> bool {
    unsafe { libc::isatty(fd.as_fd().as_raw_fd()) == 1 }
}

pub fn columns(fd: &impl AsFd) -> Option<usize> {
    let mut ws = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };

    if unsafe { libc::ioctl(fd.as_fd().as_raw_fd(), libc::TIOCGWINSZ, &mut ws) } != 0 {
        return None;
    }
    (ws.ws_col > 0).then_some(usize::from(ws.ws_col))
}

pub struct NoEcho {
    fd: i32,
    saved: libc::termios,
}

impl NoEcho {
    pub fn new(fd: &impl AsFd) -> io::Result<NoEcho> {
        let fd = fd.as_fd().as_raw_fd();

        let mut t: libc::termios = unsafe { std::mem::zeroed() };

        if unsafe { libc::tcgetattr(fd, &mut t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let saved = t;
        t.c_lflag &= !libc::ECHO;

        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(NoEcho { fd, saved })
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved) };
    }
}
