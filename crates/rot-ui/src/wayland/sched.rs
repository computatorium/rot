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

