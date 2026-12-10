use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use rot_ui::Waker;

use crate::proc::{Proc, ProcSampler};
use crate::res::{ResSampler, Resources, Summary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,

    Processes,

    Resources,
}

pub enum Tick {
    Processes { procs: Vec<Proc>, summary: Summary },
    Resources(Box<Resources>),
}

pub const JOB: &str = "rot-monitor sampler";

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

pub struct Sampled {
    samplers: Samplers,
    epoch: u64,
    tick: Tick,
}

pub struct Due(u64);

const PRIME: Duration = Duration::from_millis(400);

pub struct Telemetry {
    waker: Waker,
    spare_procs: Vec<Proc>,
    spare_res: Option<Box<Resources>>,
    pss: bool,
    interval: Duration,
    mode: Mode,

    visible: Arc<HashSet<u32>>,

    samplers: Option<Samplers>,
    in_flight: bool,

    reset: bool,

    again: bool,

    epoch: u64,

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
            spare_procs: Vec::new(),
            spare_res: None,
            visible: Arc::default(),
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
            self.sample();
        }
    }

    pub fn set_pss(&mut self, pss: bool) {
        self.pss = pss;
    }

    pub fn set_interval(&mut self, d: Duration) {
        self.interval = d;
        if self.mode != Mode::Off && !self.in_flight {
            self.arm(d);
        }
    }

    pub fn recycle_procs(&mut self, old: Vec<Proc>) {
        self.spare_procs = old;
    }

    pub fn recycle_resources(&mut self, old: Box<Resources>) {
        self.spare_res = Some(old);
    }

    pub fn set_visible(&mut self, pids: Vec<u32>) {
        self.visible = Arc::new(pids.into_iter().collect());
    }

    pub fn now(&mut self) {
        if self.mode != Mode::Off {
            self.sample();
        }
    }

    pub fn due(&mut self, d: Due) {
        if d.0 == self.timer && self.mode != Mode::Off {
            self.sample();
        }
    }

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

        self.timer += 1;
        let mut samplers = self.samplers.take();
        let reset = std::mem::take(&mut self.reset);
        let (mode, epoch, my_uid) = (self.mode, self.epoch, rot_sys::user::uid());
        let visible = if self.pss {
            Arc::clone(&self.visible)
        } else {
            Arc::default()
        };
        let mut procs = std::mem::take(&mut self.spare_procs);
        let mut res = self.spare_res.take();
        let job = move || {
            let mut s = samplers.take().unwrap_or_else(Samplers::system);
            if reset {
                s.reset();
            }
            let tick = match mode {
                Mode::Resources => {
                    let mut r = res.take().unwrap_or_default();
                    s.res.sample(&mut r);
                    Tick::Resources(r)
                }
                Mode::Processes | Mode::Off => {
                    s.procs.sample(&visible, my_uid, &mut procs);
                    Tick::Processes {
                        procs,
                        summary: s.res.summary(),
                    }
                }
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
