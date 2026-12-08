//! The one channel the UI blocks on: input, resize and worker events. Nothing polls on a timer.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use ratatui::crossterm::event::{self, Event, KeyEvent, KeyEventKind};

use crate::install::exec::WorkerMsg;

pub enum AppEvent {
    Key(KeyEvent),
    Paste(String),
    Resize,
    Worker(WorkerMsg),
    InputClosed(String),
}

const PAUSE: u8 = b'P';
const RESUME: u8 = b'R';
const QUIT: u8 = b'Q';
const ACK: u8 = b'A';

pub struct Input {
    ctl: UnixStream,
    paused: bool,
}

/// In raw mode Ctrl-C is a key, and a child's Ctrl-C must not end the installer; exec restores default handlers.
pub fn shield_signals() -> Result<()> {
    let flag = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(libc::SIGINT, Arc::clone(&flag))
        .context("installing the SIGINT handler")?;
    signal_hook::flag::register(libc::SIGQUIT, flag).context("installing the SIGQUIT handler")?;
    Ok(())
}

impl Input {
    pub fn spawn(tx: Sender<AppEvent>) -> Result<Input> {
        let (ctl, ctl_thread) = UnixStream::pair().context("creating the input control socket")?;
        let (winch_r, winch_w) = UnixStream::pair().context("creating the resize pipe")?;
        winch_r.set_nonblocking(true)?;
        winch_w.set_nonblocking(true)?;
        signal_hook::low_level::pipe::register(libc::SIGWINCH, winch_w)
            .context("installing the SIGWINCH handler")?;
        thread::Builder::new()
            .name("rot-input".into())
            .spawn(move || input_loop(tx, ctl_thread, winch_r))
            .context("starting the input thread")?;
        Ok(Input { ctl, paused: false })
    }

    pub fn pause(&mut self) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        self.ctl.write_all(&[PAUSE])?;
        let mut b = [0u8; 1];
        self.ctl.read_exact(&mut b)?;
        self.paused = true;
        Ok(())
    }

    pub fn resume(&mut self) -> Result<()> {
        if !self.paused {
            return Ok(());
        }
        self.ctl.write_all(&[RESUME])?;
        self.paused = false;
        Ok(())
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.ctl.write_all(&[QUIT]);
    }
}

fn drain(s: &mut UnixStream) {
    let mut buf = [0u8; 64];
    while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
}

fn input_loop(tx: Sender<AppEvent>, mut ctl: UnixStream, mut winch: UnixStream) {
    let tty = libc::STDIN_FILENO;
    loop {
        let mut fds = [
            libc::pollfd {
                fd: tty,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: ctl.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: winch.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: fds is a valid array of three pollfd structures.
        let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if r < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            let _ = tx.send(AppEvent::InputClosed(format!("poll failed: {err}")));
            return;
        }
        if fds[2].revents & libc::POLLIN != 0 {
            drain(&mut winch);
            if tx.send(AppEvent::Resize).is_err() {
                return;
            }
        }
        if fds[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 {
            let mut b = [0u8; 1];
            match ctl.read(&mut b) {
                Ok(1) if b[0] == PAUSE => {
                    if ctl.write_all(&[ACK]).is_err() {
                        return;
                    }
                    // Block until resumed; the terminal belongs to a child.
                    loop {
                        match ctl.read(&mut b) {
                            Ok(1) if b[0] == RESUME => break,
                            Ok(1) if b[0] == PAUSE => {
                                if ctl.write_all(&[ACK]).is_err() {
                                    return;
                                }
                            }
                            Ok(1) => {}
                            _ => return,
                        }
                    }
                    // Size may have changed while paused.
                    drain(&mut winch);
                    if tx.send(AppEvent::Resize).is_err() {
                        return;
                    }
                    continue;
                }
                Ok(1) if b[0] == RESUME => continue,
                _ => return,
            }
        }
        if fds[0].revents & libc::POLLIN != 0 {
            if let Err(e) = read_terminal(&tx) {
                let _ = tx.send(AppEvent::InputClosed(format!(
                    "reading the terminal failed: {e}"
                )));
                return;
            }
        } else if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
            let _ = tx.send(AppEvent::InputClosed("the terminal was closed".into()));
            return;
        }
    }
}

fn read_terminal(tx: &Sender<AppEvent>) -> std::io::Result<()> {
    while event::poll(Duration::ZERO)? {
        let ev = match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => AppEvent::Key(k),
            Event::Paste(s) => AppEvent::Paste(s),
            Event::Resize(_, _) => AppEvent::Resize,
            _ => continue,
        };
        if tx.send(ev).is_err() {
            return Ok(());
        }
    }
    Ok(())
}
