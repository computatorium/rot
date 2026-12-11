use std::io;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Mutex, MutexGuard};

use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
use signal_hook::iterator::Signals;
use signal_hook::low_level::emulate_default_handler;

use rustix::process::{Pid, PidfdFlags, Signal as Sig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
    Stop,
    Cont,
}

impl Signal {
    pub(crate) fn sig(self) -> Sig {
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
        Ok(Pidfd(rustix::process::pidfd_open(
            pid,
            PidfdFlags::empty(),
        )?))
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
    Ok(rustix::process::setpriority_process(
        Some(pid_of(pid)?),
        nice,
    )?)
}

#[allow(
    unsafe_code,
    reason = "signal(2) has no safe wrapper; SIG_DFL installs no handler"
)]
pub fn default_sigpipe() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

type Handler = Arc<dyn Fn() + Send + Sync>;

struct Dispatch {
    started: bool,
    handlers: Vec<Handler>,
    echo: Option<(OwnedFd, rustix::termios::Termios)>,
}

static DISPATCH: Mutex<Dispatch> = Mutex::new(Dispatch {
    started: false,
    handlers: Vec::new(),
    echo: None,
});

const TERMINATING: [i32; 4] = [SIGINT, SIGTERM, SIGHUP, SIGQUIT];

fn dispatch() -> io::Result<MutexGuard<'static, Dispatch>> {
    let mut d = DISPATCH
        .lock()
        .map_err(|_| io::Error::other("the signal dispatcher is poisoned"))?;
    if !d.started {
        let mut signals = Signals::new(TERMINATING)?;
        std::thread::Builder::new()
            .name("rot-signals".into())
            .spawn(move || {
                for sig in signals.forever() {
                    deliver(sig);
                }
            })?;
        d.started = true;
    }
    Ok(d)
}

fn deliver(sig: i32) {
    let handlers = match DISPATCH.lock() {
        Ok(mut d) if sig == SIGQUIT || d.handlers.is_empty() => {
            if let Some((fd, saved)) = d.echo.take() {
                let _ =
                    rustix::termios::tcsetattr(&fd, rustix::termios::OptionalActions::Now, &saved);
            }
            Vec::new()
        }
        Ok(d) => d.handlers.clone(),
        Err(_) => Vec::new(),
    };
    if handlers.is_empty() {
        let _ = emulate_default_handler(sig);
    }
    for h in handlers {
        h();
    }
}

pub fn on_terminate(f: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    dispatch()?.handlers.push(Arc::new(f));
    Ok(())
}

pub(crate) fn restore_on_terminate(
    fd: OwnedFd,
    saved: rustix::termios::Termios,
) -> io::Result<bool> {
    let mut d = dispatch()?;
    if d.echo.is_some() {
        return Ok(false);
    }
    d.echo = Some((fd, saved));
    Ok(true)
}

pub(crate) fn forget_terminal() {
    if let Ok(mut d) = DISPATCH.lock() {
        d.echo = None;
    }
}
