use std::time::{Duration, Instant};

pub const SLEEP_LOCK_WAIT: Duration = Duration::from_secs(2);

const MIN_WAIT: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub lock: bool,

    pub dpms_off: bool,

    pub suspend: Option<Duration>,

    pub next: Duration,
}

#[derive(Clone, Debug)]
pub struct Idle {
    lock_after: Option<Duration>,
    dpms_after: Option<Duration>,
    suspend_after: Vec<Duration>,
    last: Instant,

    lock_done: bool,
    suspend_asked: usize,
}

fn secs(s: u32) -> Option<Duration> {
    (s != 0).then(|| Duration::from_secs(u64::from(s)))
}

impl Default for Idle {
    fn default() -> Idle {
        Idle::new(0, 0, [0, 0], Instant::now())
    }
}

impl Idle {
    pub fn new(lock_after: u32, dpms_after: u32, suspend_after: [u32; 2], now: Instant) -> Idle {
        let mut i = Idle {
            lock_after: None,
            dpms_after: None,
            suspend_after: Vec::new(),
            last: now,
            lock_done: false,
            suspend_asked: 0,
        };
        i.configure(lock_after, dpms_after, suspend_after);
        i
    }

    pub fn configure(&mut self, lock_after: u32, dpms_after: u32, suspend_after: [u32; 2]) {
        self.lock_after = secs(lock_after);
        self.dpms_after = secs(dpms_after);
        self.suspend_after = suspend_after.into_iter().filter_map(secs).collect();
        self.suspend_after.sort();
        self.suspend_after.dedup();
        self.suspend_asked = 0;
    }

    pub fn enabled(&self) -> bool {
        self.lock_after.is_some() || self.dpms_after.is_some() || !self.suspend_after.is_empty()
    }

    pub fn activity(&mut self, now: Instant) {
        self.last = now;
        self.lock_done = false;
        self.suspend_asked = 0;
    }

    pub fn tick(&mut self, now: Instant, inhibited: bool, locked: bool, dpms_off: bool) -> Verdict {
        if inhibited {
            self.activity(now);
        }
        let idle = now.saturating_duration_since(self.last);
        let mut v = Verdict {
            lock: false,
            dpms_off: false,
            suspend: None,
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
        if let Some(&s) = self.suspend_after.get(self.suspend_asked) {
            soonest = soonest.min(s);
            if idle >= s {
                self.suspend_asked += 1;
                v.suspend = Some(idle);
            } else {
                v.next = v.next.min(s - idle);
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
