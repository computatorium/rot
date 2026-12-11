use std::io;
use std::os::fd::OwnedFd;

use rustix::process::{Pid, PidfdFlags, Signal as Sig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
    Stop,
    Cont,
}

impl Signal {
    fn sig(self) -> Sig {
        match self {
            Signal::Term => Sig::TERM,
            Signal::Kill => Sig::KILL,
            Signal::Stop => Sig::STOP,
            Signal::Cont => Sig::CONT,
        }
    }
}

pub struct Pidfd(OwnedFd);

impl Pidfd {
    pub fn open(pid: u32) -> io::Result<Pidfd> {
        let pid = pid_of(pid)?;
        Ok(Pidfd(rustix::process::pidfd_open(pid, PidfdFlags::empty())?))
    }

    pub fn send(&self, signal: Signal) -> io::Result<()> {
        Ok(rustix::process::pidfd_send_signal(&self.0, signal.sig())?)
    }
}

fn pid_of(pid: u32) -> io::Result<Pid> {
    i32::try_from(pid)
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a process id"))
}

pub fn send(pid: u32, signal: Signal) -> io::Result<()> {
    Pidfd::open(pid)?.send(signal)
}

pub fn set_priority(pid: u32, nice: i32) -> io::Result<()> {
    Ok(rustix::process::setpriority_process(Some(pid_of(pid)?), nice)?)
}

#[allow(unsafe_code, reason = "signal(2) has no safe wrapper; SIG_DFL installs no handler")]
pub fn default_sigpipe() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

pub fn on_terminate(f: impl Fn() + Send + 'static) -> io::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    std::thread::Builder::new()
        .name("rot-terminate".into())
        .spawn(move || {
            for _ in signals.forever() {
                f();
            }
        })
        .map(drop)
}
