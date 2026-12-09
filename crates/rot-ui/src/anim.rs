//! Animation values over the frame clock.
//!
//! A [`Tween`] moves one number from `from` to `to` in the theme's motion
//! duration with its easing (`appearance.motion_ms`, `appearance.easing`).
//! With motion off the duration is 0, so the tween is finished the moment it
//! starts: the value is the target and the widget asks for no frames.
//!
//! ```text
//! // in Widget::changed / input:   self.t = Tween::new(from, to, now, &cx.theme.tokens.motion);
//! // in Widget::frame(cx, t):      self.v = self.t.value(t.now);
//! //                               if !self.t.done(t.now) { cx.request_frame(); }
//! ```

use std::time::Instant;

use rot_theme::{Easing, Motion};

/// One value moving to a target over the motion duration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    ms: u16,
    easing: Easing,
}

impl Tween {
    /// A tween that starts at `now` with the motion tokens' duration (0
    /// when motion is off) and easing.
    pub fn new(from: f32, to: f32, now: Instant, motion: &Motion) -> Tween {
        Tween {
            from,
            to,
            start: now,
            ms: motion.effective_duration_ms(),
            easing: motion.easing,
        }
    }

    /// The target value.
    pub fn target(&self) -> f32 {
        self.to
    }

    /// Progress at `now`, 0..=1; 1 once finished (always for a zero
    /// duration).
    fn fraction(&self, now: Instant) -> f32 {
        if self.ms == 0 {
            return 1.0;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() * 1000.0;
        (t / f32::from(self.ms)).min(1.0)
    }

    /// The value at `now`.
    pub fn value(&self, now: Instant) -> f32 {
        let f = self.fraction(now);
        if f >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * self.easing.apply(f)
    }

    /// The tween reached its target: no more frames are needed.
    pub fn done(&self, now: Instant) -> bool {
        self.fraction(now) >= 1.0
    }
}

