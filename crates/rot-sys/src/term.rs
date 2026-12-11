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

const MAX_SECRET: usize = 16 * 1024;

pub fn read_secret_line(reader: &mut impl io::Read) -> io::Result<crate::secret::Secret> {
    let mut buf: zeroize::Zeroizing<Vec<u8>> =
        zeroize::Zeroizing::new(Vec::with_capacity(MAX_SECRET));
    let mut byte = [0u8; 1];
    while reader.read(&mut byte)? == 1 {
        let [b] = byte;
        if b == b'\n' {
            break;
        }
        if buf.len() >= MAX_SECRET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the secret is too long",
            ));
        }
        buf.push(b);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    crate::secret::Secret::from_utf8(std::mem::take(&mut *buf))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the secret is not text"))
}

pub fn prompt_secret(label: &str, fd: Option<u32>) -> io::Result<crate::secret::Secret> {
    use io::Write;
    if let Some(fd) = fd {
        let mut file = std::fs::File::open(format!("/proc/self/fd/{fd}"))?;
        return read_secret_line(&mut file);
    }
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "there is no terminal to ask on; pass the secret on a file descriptor (--password-fd)",
            )
        })?;
    let guard = NoEcho::new(&tty)?;
    let mut out = &tty;
    write!(out, "{label}")?;
    out.flush()?;
    let secret = read_secret_line(&mut &tty);
    drop(guard);
    writeln!(out)?;
    secret
}
