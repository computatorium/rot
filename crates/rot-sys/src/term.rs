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
    guarded: bool,
}

impl NoEcho {
    pub fn new(fd: &impl AsFd) -> io::Result<NoEcho> {
        let fd = fd.as_fd().try_clone_to_owned()?;
        let saved = tcgetattr(&fd)?;
        let guarded = crate::signal::restore_on_terminate(fd.try_clone()?, saved.clone())?;
        let mut t = saved.clone();
        t.local_modes.remove(LocalModes::ECHO);
        if let Err(e) = tcsetattr(&fd, OptionalActions::Now, &t) {
            if guarded {
                crate::signal::forget_terminal();
            }
            return Err(e.into());
        }
        Ok(NoEcho { fd, saved, guarded })
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        if self.guarded {
            crate::signal::forget_terminal();
        }
        let _ = tcsetattr(&self.fd, OptionalActions::Now, &self.saved);
    }
}
