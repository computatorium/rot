//! Sampling on the shared worker model. A sample is a `Waker::spawn_job`
//! that owns the samplers for its duration and hands them back with the
//! result; the next deadline is a `Waker::send_after` message. While the
//! mode is [`Mode::Off`] nothing is scheduled and nothing wakes the loop.

use std::collections::HashSet;
use std::time::Duration;

use rot_ui::Waker;

use crate::proc::{Proc, ProcSampler};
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

/// The thread name of a sampling job, as a failed job reports it.
pub const JOB: &str = "rot-monitor sampler";

/// The samplers; they carry the history that rates are computed from.
struct Samplers {
    procs: ProcSampler,
    res: ResSampler,
}

impl Samplers {
    fn system() -> Samplers {
        Samplers {
            procs: ProcSampler::system(),
            res: ResSampler::system(),
        }
    }

    fn reset(&mut self) {
        self.procs.reset();
        self.res.reset();
    }
}

/// A sampling job's result: the samplers come back with the sample.
pub struct Sampled {
    samplers: Samplers,
    epoch: u64,
    tick: Tick,
}

/// A deadline of the generation it carries has come.
pub struct Due(u64);

/// The first sample after a mode starts has no history; a second one comes
/// this soon after, so CPU percentages appear without waiting a full
/// interval.
const PRIME: Duration = Duration::from_millis(400);

/// What is sampled and when. It lives on the UI thread and never reads
/// anything itself.
pub struct Telemetry {
    waker: Waker,
    pss: bool,
    interval: Duration,
    mode: Mode,
    /// Rows on screen: the only ones whose PSS is read.
    visible: HashSet<u32>,
    /// Idle samplers; `None` before the first job and while one runs.
    samplers: Option<Samplers>,
    in_flight: bool,
    /// The samplers' history is stale (the mode changed).
    reset: bool,
    /// A sample was asked for while one was running.
    again: bool,
    /// Counts mode changes; a result of an older one is dropped.
    epoch: u64,
    /// Counts armed deadlines; only the newest one fires.
    timer: u64,
    primed: bool,
}

impl Telemetry {
    pub fn new(waker: Waker, interval: Duration, pss: bool) -> Telemetry {
        Telemetry {
            waker,
            pss,
            interval,
            mode: Mode::Off,
            visible: HashSet::new(),
            samplers: None,
            in_flight: false,
            reset: false,
            again: false,
            epoch: 0,
            timer: 0,
            primed: false,
        }
    }

    pub fn set_mode(&mut self, m: Mode) {
        if m == self.mode {
            return;
        }
        self.mode = m;
        self.epoch += 1;
        self.timer += 1;
        self.reset = true;
        self.primed = false;
        if m != Mode::Off {
            // Prime now; the second sample follows shortly.
            self.sample();
        }
    }

    pub fn set_interval(&mut self, d: Duration) {
        self.interval = d;
        if self.mode != Mode::Off && !self.in_flight {
            self.arm(d);
        }
    }

    pub fn set_visible(&mut self, pids: Vec<u32>) {
        self.visible = pids.into_iter().collect();
    }

    /// Sample now.
    pub fn now(&mut self) {
        if self.mode != Mode::Off {
            self.sample();
        }
    }

    /// A deadline message arrived.
    pub fn due(&mut self, d: Due) {
        if d.0 == self.timer && self.mode != Mode::Off {
            self.sample();
        }
    }

    /// A sampling job finished: take its samplers back, schedule the next
    /// sample and return the sample if it is still wanted.
    pub fn sampled(&mut self, s: Sampled) -> Option<Tick> {
        self.in_flight = false;
        self.samplers = Some(s.samplers);
        if self.mode == Mode::Off {
            return None;
        }
        let current = s.epoch == self.epoch;
        if !current || self.again {
            self.sample();
        } else {
            let delay = if self.primed {
                self.interval
            } else {
                PRIME.min(self.interval)
            };
            self.primed = true;
            self.arm(delay);
        }
        current.then_some(s.tick)
    }

    /// A sampling job panicked: its samplers are gone; start afresh.
    pub fn failed(&mut self) {
        self.in_flight = false;
        self.samplers = None;
        self.reset = false;
        self.primed = false;
        if self.mode != Mode::Off {
            self.arm(self.interval);
        }
    }

    fn arm(&mut self, after: Duration) {
        self.timer += 1;
        self.waker.send_after(after, Due(self.timer));
    }

    fn sample(&mut self) {
        if self.in_flight {
            self.again = true;
            return;
        }
        self.again = false;
        self.in_flight = true;
        // A pending deadline is superseded by this sample.
        self.timer += 1;
        let mut samplers = self.samplers.take();
        let reset = std::mem::take(&mut self.reset);
        let (mode, epoch, my_uid) = (self.mode, self.epoch, rot_sys::user::uid());
        let visible = if self.pss {
            self.visible.clone()
        } else {
            HashSet::new()
        };
        let job = move || {
            let mut s = samplers.take().unwrap_or_else(Samplers::system);
            if reset {
                s.reset();
            }
            let tick = match mode {
                Mode::Resources => Tick::Resources(Box::new(s.res.sample())),
                Mode::Processes | Mode::Off => Tick::Processes {
                    procs: s.procs.sample(&visible, my_uid),
                    summary: s.res.summary(),
                },
            };
            Sampled {
                samplers: s,
                epoch,
                tick,
            }
        };
        if let Err(e) = self.waker.spawn_job(JOB, job) {
            eprintln!("rot-monitor: cannot start the sampler: {e}");
            self.failed();
        }
    }
}
