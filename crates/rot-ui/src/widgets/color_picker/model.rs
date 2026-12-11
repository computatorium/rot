use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorModel {
    hsv: Hsv,
    alpha: u8,
}

impl ColorModel {
    pub fn new(c: Rgba) -> ColorModel {
        ColorModel {
            hsv: c.to_hsv(),
            alpha: c.a,
        }
    }

    pub fn rgba(&self) -> Rgba {
        Rgba::from_hsv(self.hsv).with_alpha(self.alpha)
    }

    pub fn hue(&self) -> f64 {
        self.hsv.h
    }

    pub fn saturation(&self) -> f64 {
        self.hsv.s
    }

    pub fn value(&self) -> f64 {
        self.hsv.v
    }

    pub fn alpha(&self) -> u8 {
        self.alpha
    }

    pub fn set_rgba(&mut self, c: Rgba) -> bool {
        if c == self.rgba() {
            return false;
        }
        let n = c.to_hsv();
        let hue = if n.s == 0.0 || n.v == 0.0 {
            self.hsv.h
        } else {
            n.h
        };
        self.hsv = Hsv {
            h: hue,
            s: if n.v == 0.0 { self.hsv.s } else { n.s },
            v: n.v,
        };
        self.alpha = c.a;
        true
    }

    pub fn set_sv(&mut self, s: f64, v: f64) -> bool {
        let n = Hsv {
            h: self.hsv.h,
            s: s.clamp(0.0, 1.0),
            v: v.clamp(0.0, 1.0),
        };
        let changed = n != self.hsv;
        self.hsv = n;
        changed
    }

    pub fn set_hue(&mut self, h: f64) -> bool {
        let h = if h.is_finite() {
            h.rem_euclid(360.0)
        } else {
            0.0
        };
        let changed = h != self.hsv.h;
        self.hsv.h = h;
        changed
    }

    pub fn set_alpha(&mut self, a: u8) -> bool {
        let changed = a != self.alpha;
        self.alpha = a;
        changed
    }
}

pub fn fraction_at(p: f32, from: f32, to: f32) -> f64 {
    if to <= from {
        return 0.0;
    }
    f64::from(((p - from) / (to - from)).clamp(0.0, 1.0))
}
