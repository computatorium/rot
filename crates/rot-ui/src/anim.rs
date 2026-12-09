use std::time::Instant;

use rot_theme::{Easing, Motion};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    ms: u16,
    easing: Easing,
}

impl Tween {
    pub fn new(from: f32, to: f32, now: Instant, motion: &Motion) -> Tween {
        Tween {
            from,
            to,
            start: now,
            ms: motion.effective_duration_ms(),
            easing: motion.easing,
        }
    }

    pub fn target(&self) -> f32 {
        self.to
    }

    fn fraction(&self, now: Instant) -> f32 {
        if self.ms == 0 {
            return 1.0;
        }
        let t = now.saturating_duration_since(self.start).as_secs_f32() * 1000.0;
        (t / f32::from(self.ms)).min(1.0)
    }

    pub fn value(&self, now: Instant) -> f32 {
        let f = self.fraction(now);
        if f >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * self.easing.apply(f)
    }

    pub fn done(&self, now: Instant) -> bool {
        self.fraction(now) >= 1.0
    }
}
