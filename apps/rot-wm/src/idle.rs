//! Idle handling as pure state machines (no Wayland, no clock of their
//! own): [`Idle`] decides when to lock and when to power the outputs off,
//! [`SleepLock`] sequences "lock before the system sleeps". The compositor
//! feeds them events and does what they answer (`session.rs`).

use std::time::{Duration, Instant};

/// How long a suspend waits for the lock to be confirmed.
pub const SLEEP_LOCK_WAIT: Duration = Duration::from_secs(2);

/// Never re-arm sooner than this (a threshold a hair away is next tick).
const MIN_WAIT: Duration = Duration::from_millis(100);

/// What the timer decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Spawn the lock command now (once per idle period).
    pub lock: bool,
    /// Power the outputs off now.
    pub dpms_off: bool,
    /// Wake again after this long.
    pub next: Duration,
}

/// The idle clock: one timestamp, updated by input in O(1); the single
/// timer calls [`Idle::tick`] and re-arms itself with `Verdict::next`.
#[derive(Clone, Debug)]
pub struct Idle {
    lock_after: Option<Duration>,
    dpms_after: Option<Duration>,
    last: Instant,
    /// The lock already ran (or the session was locked) in this idle period.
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

    /// Configuration reloaded: new thresholds, the idle period continues.
    pub fn configure(&mut self, lock_after: u32, dpms_after: u32) {
        self.lock_after = secs(lock_after);
        self.dpms_after = secs(dpms_after);
    }

    /// Any timer configured at all.
    pub fn enabled(&self) -> bool {
        self.lock_after.is_some() || self.dpms_after.is_some()
    }

    /// Input (or a wake): the idle period starts over.
    pub fn activity(&mut self, now: Instant) {
        self.last = now;
        self.lock_done = false;
    }

    /// The timer fired. `inhibited`: an idle inhibitor is active (counts as
    /// activity); `locked`: the session lock is held or pending (no second
    /// locker); `dpms_off`: outputs already off.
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
        // Everything fired: sleep a whole period, input moves `last`.
        if v.next == Duration::MAX {
            v.next = soonest;
        }
        v.next = v.next.max(MIN_WAIT);
        v
    }
}

/// "Lock before sleep" sequencing for logind's `PrepareForSleep`, holding a
/// delay inhibitor until the lock is confirmed or [`SLEEP_LOCK_WAIT`] ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SleepLock {
    waiting: bool,
}

/// What to do after a [`SleepLock`] event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Spawn the lock command.
    pub spawn: bool,
    /// Start the [`SLEEP_LOCK_WAIT`] timer.
    pub arm_timeout: bool,
    /// Let the system sleep: release the inhibitor.
    pub release: bool,
}

impl SleepLock {
    /// `PrepareForSleep(start)`. `enabled`: `lock_before_sleep`; `locked`:
    /// the session is already locked (pending counts: the lock is coming).
    /// `confirmed`: the lock is confirmed (outputs show it).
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

    /// The session lock was confirmed.
    pub fn lock_confirmed(&mut self) -> Step {
        self.finish()
    }

    /// The wait ran out.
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

