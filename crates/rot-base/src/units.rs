//! Logical bounds, physical pixel rectangles and the one rounding rule.
//!
//! Layout works in logical pixels on *edges* (`x0, y0, x1, y1`), never on
//! origin + size: two boxes that share an edge hold the very same value,
//! so [`snap`], which rounds each edge independently, puts both on the same
//! physical pixel at every scale. Sizes are derived after rounding.
//!
//! Logical to physical goes **only** through [`px`], on each edge, never on
//! sizes. The compositor's geometry (`rot-layout`, `f64` origin + size)
//! calls the same [`px`].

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

    /// Smallest rectangle covering both; an empty operand is ignored.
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

/// One logical coordinate in physical pixels: the product is computed in
/// `f64` and rounded half away from zero. This is the only place Rot turns
/// logical coordinates into pixels. Apply it to edges, never to sizes.
/// Out-of-range results saturate.
pub fn px(v: impl Into<f64>, scale: impl Into<f64>) -> i32 {
    half_away(v.into() * scale.into()) as i32
}

/// `v` rounded to the nearest whole number, halves away from zero.
fn half_away(v: f64) -> f64 {
    let whole = v.trunc();
    if (v - whole).abs() >= 0.5 {
        whole + v.signum()
    } else {
        whole
    }
}

/// `v` rounded to the nearest multiple of `step` (halves away from zero),
/// with binary float noise removed (`0.1 * 3` is `0.3`). A `step` of zero or
/// less returns `v`.
pub fn round_step(v: f64, step: f64) -> f64 {
    if step <= 0.0 || !v.is_finite() {
        return v;
    }
    let s = half_away(v / step) * step;
    half_away(s * 1e9) / 1e9
}

/// The physical pixel a logical *point* falls in (floor, in `f64`): pointer
/// hit testing. Edges and sizes use [`px`]; a pointer is not an edge, it is
/// inside the pixel whose area contains it.
pub fn hit_px(v: impl Into<f64>, scale: impl Into<f64>) -> i32 {
    (v.into() * scale.into()).floor() as i32
}

/// Snap logical bounds to physical pixels by rounding each edge. The result
/// is never inverted (`x1 >= x0`, `y1 >= y0`).
pub fn snap(b: Bounds, scale: f32) -> PxRect {
    let x0 = px(b.x0, scale);
    let y0 = px(b.y0, scale);
    PxRect::new(x0, y0, px(b.x1, scale).max(x0), px(b.y1, scale).max(y0))
}

/// A logical line width (border, bevel) as whole physical pixels, at least 1.
pub fn line_px(logical: f32, scale: f32) -> i32 {
    px(logical, scale).max(1)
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
    fn rounds_half_away_from_zero() {
        assert_eq!(px(0.5, 1.0), 1);
        assert_eq!(px(-0.5, 1.0), -1);
        assert_eq!(px(1.5, 1.0), 2);
        assert_eq!(px(2.5f32, 1.0f32), 3);
        assert_eq!(px(-2.5, 1.0), -3);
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
    fn rect_algebra() {
        let a = PxRect::new(0, 0, 10, 10);
        let b = PxRect::new(5, 5, 20, 20);
        assert_eq!(a.union(&b), PxRect::new(0, 0, 20, 20));
        assert_eq!(a.intersect(&b), PxRect::new(5, 5, 10, 10));
        assert!(a.intersects(&b));
        assert!(
            !a.intersects(&PxRect::new(10, 0, 12, 5)),
            "touching is not overlapping"
        );
        assert_eq!(a.union(&PxRect::default()), a);
        assert_eq!(a.area(), 100);
    }
}
