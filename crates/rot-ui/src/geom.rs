//! Logical bounds, physical pixel rectangles and pixel snapping.
//!
//! These live in `rot-base` (one rounding rule for every crate); this
//! module re-exports them under the paths the toolkit has always used.

pub use rot_base::{Bounds, Damage, PxRect, hit_px, line_px, px, round_step, snap};

#[cfg(test)]
mod tests {
    use super::*;

    /// The toolkit (`f32` edges) and the compositor (`f64` origin + size)
    /// must snap the same logical edge to the same physical pixel.
    #[test]
    fn toolkit_and_compositor_snap_identically() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            state.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        // Quarter-pixel multiples are exact in f32 and f64, so the compositor's
        // `x + w` reproduces the toolkit's `x1` bit for bit.
        let edge = |n: u64| (n % 16_000) as f32 / 4.0;
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            for _ in 0..10_000 {
                let (a, b) = (edge(next()), edge(next()));
                let (c, d) = (edge(next()), edge(next()));
                let (x0, x1) = (a.min(b), a.max(b));
                let (y0, y1) = (c.min(d), c.max(d));
                let ui = snap(Bounds::new(x0, y0, x1, y1), scale);
                let wm = rot_layout::snap(
                    rot_layout::Rect::new(
                        f64::from(x0),
                        f64::from(y0),
                        f64::from(x1) - f64::from(x0),
                        f64::from(y1) - f64::from(y0),
                    ),
                    f64::from(scale),
                );
                assert_eq!(
                    (ui.x0, ui.y0, ui.x1, ui.y1),
                    (wm.x, wm.y, wm.right(), wm.bottom()),
                    "edges ({x0},{y0},{x1},{y1}) at scale {scale}"
                );
            }
        }
    }
}
