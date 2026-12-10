pub use rot_base::{Bounds, Damage, PxRect, hit_px, line_px, px, round_step, snap};

pub fn device_step(v: f32, scale: f32) -> f32 {
    round_step(f64::from(v), 1.0 / f64::from(scale.max(f32::EPSILON))) as f32
}
