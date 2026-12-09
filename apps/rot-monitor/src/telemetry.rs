//! The sampling thread. It exists only after the first sample was wanted;
//! while the mode is [`Mode::Off`] it blocks on its command channel (no
//! timer, no wake-up) and while a mode is on it sleeps until the next
//! deadline on that same channel.

use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rot_ui::Waker;

use crate::proc::{self, Proc, ProcSampler};
use crate::res::{ResSampler, Resources, Summary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Nothing is read.
    Off,
    /// Processes plus the status bar summary.
    Processes,
    /// CPU per core, memory, network, disks, GPU, temperatures.
    Resources,
}

/// One sample, delivered to the UI thread.
pub enum Tick {
    Processes { procs: Vec<Proc>, summary: Summary },
    Resources(Box<Resources>),
}

enum Cmd {
    Mode(Mode),
    Interval(Duration),
    /// Rows on screen: the only ones whose PSS is read.
    Visible(Vec<u32>),
    /// Sample now.
    Now,
}

/// The way to the sampling thread.
pub struct Telemetry {
    tx: mpsc::Sender<Cmd>,
}

/// The first sample after a mode starts has no history; a second one comes
/// this soon after, so CPU percentages appear without waiting a full
/// interval.
const PRIME: Duration = Duration::from_millis(400);

impl Telemetry {
    pub fn spawn(waker: Waker, interval: Duration, pss: bool) -> Option<Telemetry> {
        let (tx, rx) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("rot-monitor sampler".into())
            .spawn(move || run(rx, waker, interval, pss));
        match started {
            Ok(_) => Some(Telemetry { tx }),
            Err(e) => {
                eprintln!("rot-monitor: cannot start the sampler: {e}");
                None
            }
        }
    }

    pub fn set_mode(&self, m: Mode) {
        let _ = self.tx.send(Cmd::Mode(m));
    }

    pub fn set_interval(&self, d: Duration) {
        let _ = self.tx.send(Cmd::Interval(d));
    }

    pub fn set_visible(&self, pids: Vec<u32>) {
        let _ = self.tx.send(Cmd::Visible(pids));
    }

    pub fn now(&self) {
        let _ = self.tx.send(Cmd::Now);
    }
}

fn run(rx: mpsc::Receiver<Cmd>, waker: Waker, mut interval: Duration, pss: bool) {
    let mut procs = ProcSampler::system();
    let mut res = ResSampler::system();
    let my_uid = proc::my_uid();
    let mut mode = Mode::Off;
    let mut visible: HashSet<u32> = HashSet::new();
    let mut next = Instant::now();
    loop {
        let cmd = if mode == Mode::Off {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        let mut sample_now = false;
        match cmd {
            Some(Cmd::Mode(m)) if m != mode => {
                mode = m;
                procs.reset();
                res.reset();
                if m != Mode::Off {
                    // Prime now; the second sample follows shortly.
                    if !sample(&mut procs, &mut res, mode, &visible, pss, my_uid, &waker) {
                        return;
                    }
                    next = Instant::now() + PRIME.min(interval);
                }
                continue;
            }
            Some(Cmd::Interval(d)) => {
                interval = d;
                next = next.min(Instant::now() + d);
                continue;
            }
            Some(Cmd::Visible(v)) => {
                visible = v.into_iter().collect();
                continue;
            }
            Some(Cmd::Now) => sample_now = true,
            Some(Cmd::Mode(_)) => continue,
            None => {}
        }
        if mode == Mode::Off || (!sample_now && Instant::now() < next) {
            continue;
        }
        if !sample(&mut procs, &mut res, mode, &visible, pss, my_uid, &waker) {
            return;
        }
        next = Instant::now() + interval;
    }
}

/// Sample and deliver; false once the UI is gone.
fn sample(
    procs: &mut ProcSampler,
    res: &mut ResSampler,
    mode: Mode,
    visible: &HashSet<u32>,
    pss: bool,
    my_uid: u32,
    waker: &Waker,
) -> bool {
    match mode {
        Mode::Off => true,
        Mode::Processes => {
            let none = HashSet::new();
            let list = procs.sample(if pss { visible } else { &none }, my_uid);
            let summary = res.summary();
            waker.send(Tick::Processes {
                procs: list,
                summary,
            })
        }
        Mode::Resources => waker.send(Tick::Resources(Box::new(res.sample()))),
    }
}
