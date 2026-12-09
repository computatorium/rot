use std::time::Instant;

use sctk::reexports::calloop::timer::{TimeoutAction, Timer};
use sctk::reexports::calloop::{LoopHandle, RegistrationToken};
use smithay_client_toolkit as sctk;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Armed {
    pub(super) timer: bool,

    pub(super) frames: usize,

    pub(super) idle: bool,
}

#[derive(Default)]
pub(super) struct TimerArm {
    armed: Option<(RegistrationToken, Instant)>,
}

impl TimerArm {
    pub(super) fn is_armed(&self) -> bool {
        self.armed.is_some()
    }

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

    pub(super) fn fired(&mut self) {
        self.armed = None;
    }
}
