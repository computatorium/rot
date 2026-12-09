pub const MIN_ZOOM: f32 = 1.0 / 64.0;
pub const MAX_ZOOM: f32 = 64.0;

pub const WHEEL_STEP: f32 = 1.25;

pub const STEPS: [f32; 25] = [
    1.0 / 64.0,
    1.0 / 48.0,
    1.0 / 32.0,
    1.0 / 24.0,
    1.0 / 16.0,
    1.0 / 12.0,
    1.0 / 8.0,
    1.0 / 6.0,
    1.0 / 4.0,
    1.0 / 3.0,
    1.0 / 2.0,
    2.0 / 3.0,
    1.0,
    1.5,
    2.0,
    3.0,
    4.0,
    6.0,
    8.0,
    12.0,
    16.0,
    24.0,
    32.0,
    48.0,
    64.0,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    Window,
    Width,
    Height,
    Fill,
    Actual,
    Zoom(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    fit: Fit,
    level: f32,
}

impl Default for Zoom {
    fn default() -> Zoom {
        Zoom::new(Fit::Window)
    }
}

pub type Pair = (f32, f32);

fn sane(z: f32) -> f32 {
    if z.is_finite() && z > 0.0 {
        z.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

impl Zoom {
    pub fn new(fit: Fit) -> Zoom {
        let level = match fit {
            Fit::Zoom(z) => sane(z),
            _ => 1.0,
        };
        Zoom { fit, level }
    }

    pub fn fit(&self) -> Fit {
        self.fit
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn set_fit(&mut self, fit: Fit) -> bool {
        if self.fit == fit {
            return false;
        }
        *self = Zoom::new(fit);
        true
    }

    pub fn resolve(&mut self, size: Pair, view: Pair) -> f32 {
        let (w, h) = size;
        self.level = if w <= 0.0 || h <= 0.0 {
            1.0
        } else {
            sane(match self.fit {
                Fit::Window => (view.0 / w).min(view.1 / h).min(1.0),
                Fit::Fill => (view.0 / w).min(view.1 / h),
                Fit::Width => view.0 / w,
                Fit::Height => view.1 / h,
                Fit::Actual => 1.0,
                Fit::Zoom(z) => z,
            })
        };
        self.level
    }

    pub fn scaled(size: Pair, level: f32) -> Pair {
        (size.0 * level, size.1 * level)
    }

    pub fn origin(&self, size: Pair, view: Pair) -> Pair {
        let (cw, ch) = Zoom::scaled(size, self.level);
        (
            ((view.0 - cw) / 2.0).max(0.0),
            ((view.1 - ch) / 2.0).max(0.0),
        )
    }

    pub fn to_image(&self, size: Pair, view: Pair, at: Pair) -> Pair {
        let o = self.origin(size, view);
        ((at.0 - o.0) / self.level, (at.1 - o.1) / self.level)
    }

    pub fn zoom_to(
        &mut self,
        level: f32,
        size: Pair,
        view: Pair,
        at: Pair,
    ) -> Option<(Pair, Pair)> {
        let z1 = sane(level);
        if (z1 - self.level).abs() < f32::EPSILON {
            return None;
        }
        let u = self.to_image(size, view, at);
        self.fit = Fit::Zoom(z1);
        self.level = z1;
        let o = self.origin(size, view);
        Some((at, (u.0 * z1 + o.0, u.1 * z1 + o.1)))
    }

    pub fn zoom_about(
        &mut self,
        factor: f32,
        size: Pair,
        view: Pair,
        at: Pair,
    ) -> Option<(Pair, Pair)> {
        self.zoom_to(self.level * factor, size, view, at)
    }

    pub fn next_step(&self, dir: i32) -> f32 {
        let l = self.level;
        let eps = l * 1e-3;
        if dir >= 0 {
            STEPS
                .iter()
                .copied()
                .find(|s| *s > l + eps)
                .unwrap_or(MAX_ZOOM)
        } else {
            STEPS
                .iter()
                .rev()
                .copied()
                .find(|s| *s < l - eps)
                .unwrap_or(MIN_ZOOM)
        }
    }

    pub fn step(&mut self, dir: i32, size: Pair, view: Pair, at: Pair) -> Option<(Pair, Pair)> {
        self.zoom_to(self.next_step(dir), size, view, at)
    }

    pub fn clamp_offset(&self, size: Pair, view: Pair, offset: Pair) -> Pair {
        let (cw, ch) = Zoom::scaled(size, self.level);
        (
            offset.0.clamp(0.0, (cw - view.0).max(0.0)),
            offset.1.clamp(0.0, (ch - view.1).max(0.0)),
        )
    }

    pub fn visible_rect(&self, size: Pair, view: Pair, offset: Pair) -> (f32, f32, f32, f32) {
        let o = self.origin(size, view);
        let l = self.level;
        let x0 = ((offset.0 - o.0) / l).clamp(0.0, size.0);
        let y0 = ((offset.1 - o.1) / l).clamp(0.0, size.1);
        let x1 = ((offset.0 + view.0 - o.0) / l).clamp(x0, size.0);
        let y1 = ((offset.1 + view.1 - o.1) / l).clamp(y0, size.1);
        (x0, y0, x1, y1)
    }
}
