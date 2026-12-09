//! Logical bounds, physical pixel rectangles and pixel snapping.
//!
//! These live in `rot-base` (one rounding rule for every crate); this
//! module re-exports them under the paths the toolkit has always used.

pub use rot_base::{Bounds, Damage, PxRect, hit_px, line_px, px, round_step, snap};

