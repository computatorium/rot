use std::io;
use std::os::fd::{AsFd, OwnedFd};

use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr};

pub fn is_tty(fd: &impl AsFd) -> bool {
    rustix::termios::isatty(fd)
}

pub fn columns(fd: &impl AsFd) -> Option<usize> {
    let ws = rustix::termios::tcgetwinsize(fd).ok()?;
    (ws.ws_col > 0).then_some(usize::from(ws.ws_col))
}

pub struct NoEcho {
    fd: OwnedFd,
    saved: Termios,
}

impl NoEcho {
    pub fn new(fd: &impl AsFd) -> io::Result<NoEcho> {
        let fd = fd.as_fd().try_clone_to_owned()?;
        let saved = tcgetattr(&fd)?;
        let mut t = saved.clone();
        t.local_modes.remove(LocalModes::ECHO);
        tcsetattr(&fd, OptionalActions::Now, &t)?;
        Ok(NoEcho { fd, saved })
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        let _ = tcsetattr(&self.fd, OptionalActions::Now, &self.saved);
    }
}
