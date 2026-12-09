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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_tween_follows_the_duration_and_easing_and_lands_on_the_target() {
        let t0 = Instant::now();
        let m = Motion {
            easing: Easing::Linear,
            ..Motion::default()
        };
        let tw = Tween::new(10.0, 20.0, t0, &m);
        assert_eq!(tw.value(t0), 10.0);
        let half = t0 + Duration::from_millis(u64::from(m.duration_ms) / 2);
        assert!((tw.value(half) - 15.0).abs() < 1e-3);
        assert!(!tw.done(half));
        let end = t0 + Duration::from_millis(u64::from(m.duration_ms));
        assert_eq!((tw.value(end), tw.done(end)), (20.0, true));
        // Before its start the value stays at the origin.
        assert_eq!(tw.value(t0 - Duration::from_millis(5)), 10.0);
    }

    #[test]
    fn motion_off_jumps_to_the_end_with_no_frames_needed() {
        let t0 = Instant::now();
        let m = Motion {
            enabled: false,
            ..Motion::default()
        };
        let tw = Tween::new(0.0, 1.0, t0, &m);
        assert_eq!((tw.value(t0), tw.done(t0)), (1.0, true));
        assert_eq!(tw.target(), 1.0);
    }

    #[test]
    fn the_configured_duration_and_easing_are_used() {
        let t0 = Instant::now();
        let m = Motion {
            duration_ms: 200,
            easing: Easing::EaseOut,
            ..Motion::default()
        };
        let tw = Tween::new(0.0, 1.0, t0, &m);
        let mid = tw.value(t0 + Duration::from_millis(100));
        assert!(mid > 0.5 && mid < 1.0, "ease-out is ahead of linear: {mid}");
        assert!(!tw.done(t0 + Duration::from_millis(199)));
        assert!(tw.done(t0 + Duration::from_millis(200)));
    }
}
