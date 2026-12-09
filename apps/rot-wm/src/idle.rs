use std::time::{Duration, Instant};

pub const SLEEP_LOCK_WAIT: Duration = Duration::from_secs(2);

const MIN_WAIT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub lock: bool,

    pub dpms_off: bool,

    pub next: Duration,
}

#[derive(Clone, Debug)]
pub struct Idle {
    lock_after: Option<Duration>,
    dpms_after: Option<Duration>,
    last: Instant,

    lock_done: bool,
}

fn secs(s: u32) -> Option<Duration> {
    (s != 0).then(|| Duration::from_secs(u64::from(s)))
}

impl Default for Idle {
    fn default() -> Idle {
        Idle::new(0, 0, Instant::now())
    }
}

impl Idle {
    pub fn new(lock_after: u32, dpms_after: u32, now: Instant) -> Idle {
        Idle {
            lock_after: secs(lock_after),
            dpms_after: secs(dpms_after),
            last: now,
            lock_done: false,
        }
    }

    pub fn configure(&mut self, lock_after: u32, dpms_after: u32) {
        self.lock_after = secs(lock_after);
        self.dpms_after = secs(dpms_after);
    }

    pub fn enabled(&self) -> bool {
        self.lock_after.is_some() || self.dpms_after.is_some()
    }

    pub fn activity(&mut self, now: Instant) {
        self.last = now;
        self.lock_done = false;
    }

    pub fn tick(&mut self, now: Instant, inhibited: bool, locked: bool, dpms_off: bool) -> Verdict {
        if inhibited {
            self.activity(now);
        }
        let idle = now.saturating_duration_since(self.last);
        let mut v = Verdict {
            lock: false,
            dpms_off: false,
            next: Duration::MAX,
        };
        let mut soonest = Duration::MAX;
        if let Some(l) = self.lock_after {
            soonest = soonest.min(l);
            if !self.lock_done {
                if idle >= l {
                    self.lock_done = true;
                    v.lock = !locked;
                } else {
                    v.next = v.next.min(l - idle);
                }
            }
        }
        if let Some(d) = self.dpms_after {
            soonest = soonest.min(d);
            if idle >= d {
                v.dpms_off = !dpms_off;
            } else {
                v.next = v.next.min(d - idle);
            }
        }

        if v.next == Duration::MAX {
            v.next = soonest;
        }
        v.next = v.next.max(MIN_WAIT);
        v
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SleepLock {
    waiting: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub spawn: bool,

    pub arm_timeout: bool,

    pub release: bool,
}

impl SleepLock {
    pub fn prepare(&mut self, start: bool, enabled: bool, locked: bool, confirmed: bool) -> Step {
        if !start {
            self.waiting = false;
            return Step::default();
        }
        if !enabled || confirmed {
            return Step {
                release: true,
                ..Step::default()
            };
        }
        self.waiting = true;
        Step {
            spawn: !locked,
            arm_timeout: true,
            release: false,
        }
    }

    pub fn lock_confirmed(&mut self) -> Step {
        self.finish()
    }

    pub fn timeout(&mut self) -> Step {
        self.finish()
    }

    fn finish(&mut self) -> Step {
        Step {
            release: std::mem::take(&mut self.waiting),
            ..Step::default()
        }
    }
}
