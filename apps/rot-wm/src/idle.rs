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

    #[cfg(test)]
    pub fn waiting(&self) -> bool {
        self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn locks_once_then_blanks_then_input_starts_over() {
        let t0 = Instant::now();
        let mut i = Idle::new(600, 900, t0);
        let v = i.tick(t0 + s(10), false, false, false);
        assert!(!v.lock && !v.dpms_off);
        assert_eq!(v.next, s(590));
        let v = i.tick(t0 + s(600), false, false, false);
        assert!(v.lock && !v.dpms_off);
        assert_eq!(v.next, s(300), "next is the blanking");
        // A spurious early tick does not lock a second time.
        let v = i.tick(t0 + s(700), false, true, false);
        assert!(!v.lock);
        let v = i.tick(t0 + s(900), false, true, false);
        assert!(!v.lock && v.dpms_off);
        assert_eq!(v.next, s(600), "all fired: one period");
        // Already off: not asked again.
        assert!(!i.tick(t0 + s(1500), false, true, true).dpms_off);
        // Input: a fresh period, the lock may run again.
        i.activity(t0 + s(2000));
        let v = i.tick(t0 + s(2000), false, false, false);
        assert_eq!(v.next, s(600));
        assert!(i.tick(t0 + s(2600), false, false, false).lock);
    }

    #[test]
    fn timer_that_is_late_still_computes_the_remaining_time() {
        let t0 = Instant::now();
        let mut i = Idle::new(600, 0, t0);
        i.activity(t0 + s(400));
        let v = i.tick(t0 + s(600), false, false, false);
        assert!(!v.lock);
        assert_eq!(v.next, s(400));
    }

    #[test]
    fn inhibitor_holds_idle_off_and_the_period_restarts_after_it() {
        let t0 = Instant::now();
        let mut i = Idle::new(600, 900, t0);
        let v = i.tick(t0 + s(1000), true, false, false);
        assert!(!v.lock && !v.dpms_off);
        assert_eq!(v.next, s(600));
        // Released: a whole period from the last inhibited tick.
        let v = i.tick(t0 + s(1100), false, false, false);
        assert!(!v.lock);
        assert!(i.tick(t0 + s(1600), false, false, false).lock);
    }

    #[test]
    fn no_lock_while_already_locked() {
        let t0 = Instant::now();
        let mut i = Idle::new(60, 0, t0);
        let v = i.tick(t0 + s(60), false, true, false);
        assert!(!v.lock);
        // Unlocking later without input does not trigger a lock either.
        assert!(!i.tick(t0 + s(500), false, false, false).lock);
    }

    #[test]
    fn zero_disables_each_part() {
        let t0 = Instant::now();
        let mut i = Idle::new(0, 120, t0);
        assert!(i.enabled());
        let v = i.tick(t0 + s(120), false, false, false);
        assert!(!v.lock && v.dpms_off);
        let mut i = Idle::new(0, 0, t0);
        assert!(!i.enabled());
        i.configure(30, 0);
        assert!(i.tick(t0 + s(30), false, false, false).lock);
    }

    #[test]
    fn sleep_locks_and_releases_when_confirmed() {
        let mut m = SleepLock::default();
        let st = m.prepare(true, true, false, false);
        assert_eq!(
            st,
            Step {
                spawn: true,
                arm_timeout: true,
                release: false
            }
        );
        assert!(m.waiting());
        assert_eq!(
            m.lock_confirmed(),
            Step {
                release: true,
                ..Step::default()
            }
        );
        // The timeout that fires afterwards releases nothing twice.
        assert_eq!(m.timeout(), Step::default());
        assert!(!m.waiting());
    }

    #[test]
    fn sleep_times_out_when_the_lock_never_comes() {
        let mut m = SleepLock::default();
        m.prepare(true, true, false, false);
        assert!(m.timeout().release);
        assert!(!m.lock_confirmed().release);
    }

    #[test]
    fn sleep_does_not_spawn_a_second_locker_and_skips_when_confirmed_or_off() {
        let mut m = SleepLock::default();
        // Lock pending: wait for it, spawn nothing.
        let st = m.prepare(true, true, true, false);
        assert!(!st.spawn && st.arm_timeout && !st.release);
        let mut m = SleepLock::default();
        let st = m.prepare(true, true, true, true);
        assert!(!st.spawn && !st.arm_timeout && st.release);
        let st = m.prepare(true, false, false, false);
        assert!(!st.spawn && st.release);
        assert!(!m.waiting());
    }

    #[test]
    fn resume_ends_the_wait() {
        let mut m = SleepLock::default();
        m.prepare(true, true, false, false);
        assert_eq!(m.prepare(false, true, false, false), Step::default());
        assert!(!m.timeout().release);
    }
}
