//! The one timer of the platform loop (core plan §2 Loop).
//!
//! Every [`crate::Ui`] of the process keeps its own deadlines. The loop
//! arms a single calloop timer for the earliest of them and re-arms it only
//! when that deadline changes; with none queued nothing is armed and the
//! loop sleeps in `epoll` until a Wayland or channel event (core plan I7).

use std::time::Instant;

use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::calloop::{LoopHandle, RegistrationToken};
use smithay_client_toolkit as sctk;

/// What the loop has armed besides its event sources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Armed {
    /// The deadline timer.
    pub(super) timer: bool,
    /// Windows waiting for a `wl_surface.frame` callback.
    pub(super) frames: usize,
    /// An idle callback continues the pump.
    pub(super) idle: bool,
}

/// The armed timer: its calloop registration and deadline.
#[derive(Default)]
pub(super) struct TimerArm {
    armed: Option<(RegistrationToken, Instant)>,
}

impl TimerArm {
    pub(super) fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

    /// Arm for `want` (the earliest deadline over all trees), keeping the
    /// registration when it already is that deadline and removing it when
    /// nothing is wanted. `fire` runs when the timer expires; it must call
    /// [`TimerArm::fired`] first.
    pub(super) fn sync<D: 'static>(
        &mut self,
        handle: &LoopHandle<'static, D>,
        want: Option<Instant>,
        fire: fn(&mut D),
    ) {
        if self.armed.map(|(_, at)| at) == want {
            return;
        }
        if let Some((token, _)) = self.armed.take() {
            handle.remove(token);
        }
        let Some(at) = want else { return };
        let token = handle.insert_source(Timer::from_deadline(at), move |_, _, d: &mut D| {
            fire(d);
            TimeoutAction::Drop
        });
        match token {
            Ok(t) => self.armed = Some((t, at)),
            Err(e) => eprintln!("rot-ui: cannot arm the timer: {e}"),
        }
    }

    /// The timer expired: its registration is gone (it was one-shot).
    pub(super) fn fired(&mut self) {
        self.armed = None;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rot_base::stats::{self, Stat};
    use sctk::reexports::calloop::EventLoop;

    use super::*;

    /// A headless loop state: the arm, the deadlines a tree would report
    /// and what the timer delivered.
    #[derive(Default)]
    struct Fake {
        arm: TimerArm,
        want: Option<Instant>,
        fired: u32,
    }

    fn fire(f: &mut Fake) {
        f.arm.fired();
        f.want = None;
        f.fired += 1;
        stats::count(Stat::Wakeups);
    }

    fn run_for(l: &mut EventLoop<'static, Fake>, f: &mut Fake, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            let left = end.saturating_duration_since(Instant::now());
            assert!(
                l.dispatch(Some(left.min(Duration::from_millis(20))), f)
                    .is_ok()
            );
            let h = l.handle();
            f.arm.sync(&h, f.want, fire);
        }
    }

    #[test]
    fn an_idle_loop_arms_nothing_and_has_zero_wakeups_in_200_ms() {
        let Ok(mut l) = EventLoop::<Fake>::try_new() else {
            panic!("event loop");
        };
        let mut f = Fake::default();
        stats::reset();
        f.arm.sync(&l.handle(), f.want, fire);
        assert!(!f.arm.is_armed());
        run_for(&mut l, &mut f, 200);
        assert_eq!((stats::get(Stat::Wakeups), f.fired), (0, 0));
        assert!(!f.arm.is_armed());
    }

    #[test]
    fn one_timer_follows_the_earliest_deadline_and_disarms_when_done() {
        let Ok(mut l) = EventLoop::<Fake>::try_new() else {
            panic!("event loop");
        };
        let mut f = Fake::default();
        stats::reset();
        let h = l.handle();
        let t0 = Instant::now();
        f.want = Some(t0 + Duration::from_secs(60));
        f.arm.sync(&h, f.want, fire);
        assert!(f.arm.is_armed());
        // An earlier deadline replaces the later one: still one timer.
        f.want = Some(t0 + Duration::from_millis(30));
        f.arm.sync(&h, f.want, fire);
        run_for(&mut l, &mut f, 150);
        assert_eq!((f.fired, stats::get(Stat::Wakeups)), (1, 1));
        assert!(!f.arm.is_armed(), "nothing left to wait for");
        // Cleared deadlines remove the registration.
        f.want = Some(Instant::now() + Duration::from_secs(60));
        f.arm.sync(&h, f.want, fire);
        f.want = None;
        f.arm.sync(&h, f.want, fire);
        assert!(!f.arm.is_armed());
    }
}
