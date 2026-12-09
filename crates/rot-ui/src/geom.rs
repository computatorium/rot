//! Logical bounds and physical pixel rectangles.
//!
//! Layout works in logical pixels on *edges* (`x0, y0, x1, y1`), never on
//! origin + size: two boxes that share an edge hold the very same `f32`,
//! so [`snap`] — which rounds each edge independently — puts both on the
//! same physical pixel at every scale. Sizes are derived after rounding
//! (the rule `rot-layout` uses for windows).

/// A box in logical pixels, stored as edges.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Bounds {
    pub const fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Bounds {
        Bounds { x0, y0, x1, y1 }
    }

    pub fn from_size(w: f32, h: f32) -> Bounds {
        Bounds::new(0.0, 0.0, w, h)
    }

    pub fn w(&self) -> f32 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn h(&self) -> f32 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// Shrink by `x` on the left/right and `y` on the top/bottom.
    pub fn inset(&self, x: f32, y: f32) -> Bounds {
        let x0 = self.x0 + x;
        let y0 = self.y0 + y;
        Bounds::new(x0, y0, (self.x1 - x).max(x0), (self.y1 - y).max(y0))
    }

    pub fn translate(&self, dx: f32, dy: f32) -> Bounds {
        Bounds::new(self.x0 + dx, self.y0 + dy, self.x1 + dx, self.y1 + dy)
    }
}

/// Physical pixel rectangle, edges with exclusive end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PxRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl PxRect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> PxRect {
        PxRect { x0, y0, x1, y1 }
    }

    pub fn w(&self) -> i32 {
        (self.x1 - self.x0).max(0)
    }

    pub fn h(&self) -> i32 {
        (self.y1 - self.y0).max(0)
    }

    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn area(&self) -> i64 {
        i64::from(self.w()) * i64::from(self.h())
    }

    pub fn intersect(&self, o: &PxRect) -> PxRect {
        PxRect::new(
            self.x0.max(o.x0),
            self.y0.max(o.y0),
            self.x1.min(o.x1),
            self.y1.min(o.y1),
        )
    }

    pub fn intersects(&self, o: &PxRect) -> bool {
        !self.intersect(o).is_empty()
    }

    pub fn union(&self, o: &PxRect) -> PxRect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        PxRect::new(
            self.x0.min(o.x0),
            self.y0.min(o.y0),
            self.x1.max(o.x1),
            self.y1.max(o.y1),
        )
    }

    /// Shrink by `n` pixels on every side.
    pub fn inset(&self, n: i32) -> PxRect {
        PxRect::new(self.x0 + n, self.y0 + n, self.x1 - n, self.y1 - n)
    }
}

/// One logical coordinate in physical pixels (round half away from zero).
pub fn px(v: f32, scale: f32) -> i32 {
    (f64::from(v) * f64::from(scale)).round() as i32
}

/// Snap logical bounds to physical pixels by rounding each edge.
pub fn snap(b: Bounds, scale: f32) -> PxRect {
    let x0 = px(b.x0, scale);
    let y0 = px(b.y0, scale);
    PxRect::new(x0, y0, px(b.x1, scale).max(x0), px(b.y1, scale).max(y0))
}

/// A logical line width (border, bevel) as whole physical pixels, at least 1.
pub fn line_px(logical: f32, scale: f32) -> i32 {
    px(logical, scale).max(1)
}

/// Damage accumulator: a few rectangles, merged when they overlap or when
/// there are too many (bounded work per frame).
#[derive(Clone, Debug, Default)]
pub struct Damage {
    rects: Vec<PxRect>,
}

const MAX_DAMAGE_RECTS: usize = 8;

impl Damage {
    pub fn add(&mut self, r: PxRect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;
        // Absorb overlapping rects so the list stays disjoint-ish.
        let mut i = 0;
        while i < self.rects.len() {
            if self.rects[i].intersects(&r) {
                r = r.union(&self.rects.swap_remove(i));
                i = 0;
            } else {
                i += 1;
            }
        }
        self.rects.push(r);
        if self.rects.len() > MAX_DAMAGE_RECTS {
            let all = self.rects.iter().fold(PxRect::default(), |a, b| a.union(b));
            self.rects.clear();
            self.rects.push(all);
        }
    }

    pub fn extend(&mut self, other: &[PxRect]) {
        for r in other {
            self.add(*r);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn rects(&self) -> &[PxRect] {
        &self.rects
    }

    pub fn take(&mut self) -> Vec<PxRect> {
        std::mem::take(&mut self.rects)
    }

    pub fn clip_to(&mut self, area: PxRect) {
        self.rects = self
            .rects
            .iter()
            .map(|r| r.intersect(&area))
            .filter(|r| !r.is_empty())
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_edges_land_on_one_pixel_at_every_scale() {
        for s in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
            let mut e = 0.0f32;
            let mut prev: Option<PxRect> = None;
            let mut total = 0;
            for w in [33.3f32, 10.1, 0.4, 57.0, 12.5] {
                let b = Bounds::new(e, 0.0, e + w, 10.0);
                e = b.x1;
                let p = snap(b, s);
                if let Some(q) = prev {
                    assert_eq!(q.x1, p.x0, "gap/overlap at scale {s}");
                }
                total += p.w();
                prev = Some(p);
            }
            assert_eq!(total, px(e, s), "widths must tile exactly at {s}");
        }
    }

    #[test]
    fn line_widths_are_whole_pixels() {
        assert_eq!(line_px(1.0, 1.0), 1);
        assert_eq!(line_px(1.0, 1.25), 1);
        assert_eq!(line_px(1.0, 1.5), 2);
        assert_eq!(line_px(1.0, 2.0), 2);
        assert_eq!(line_px(0.2, 1.0), 1);
    }

    #[test]
    fn damage_merges_and_stays_bounded() {
        let mut d = Damage::default();
        d.add(PxRect::new(0, 0, 10, 10));
        d.add(PxRect::new(5, 5, 20, 20));
        assert_eq!(d.rects(), &[PxRect::new(0, 0, 20, 20)]);
        for i in 0..20 {
            d.add(PxRect::new(100 + i * 20, 0, 110 + i * 20, 5));
        }
        assert!(d.rects().len() <= MAX_DAMAGE_RECTS);
        d.add(PxRect::new(3, 3, 3, 9));
        assert!(d.rects().iter().all(|r| !r.is_empty()));
    }
}
