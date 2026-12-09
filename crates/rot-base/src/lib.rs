//! Rot's shared vocabulary (`docs/plans/core.md` §2).
//!
//! Every crate that measures, snaps, damages, caches or counts does so
//! through this crate, so there is exactly one rule for each:
//!
//! - [`units`]: logical [`Bounds`] (edges, `f32`), physical [`PxRect`]
//!   (edges, `i32`) and the single logical-to-physical rounding rule
//!   ([`px`], [`snap`], [`line_px`]).
//! - [`Damage`]: a fixed-capacity set of physical rectangles; no heap.
//! - [`Lru`]: a byte-bounded least-recently-used map with O(1) operations.
//! - [`stats`]: thread-local counters, one add each.
//! - [`CountingAlloc`] (feature `count-alloc`): per-thread allocation counts.
//!
//! The crate has no dependencies and performs no I/O.

mod damage;
mod lru;
pub mod stats;
mod units;

// The allocator wrapper is the one unsafe code of the crate.
#[cfg(feature = "count-alloc")]
#[allow(unsafe_code, reason = "implements GlobalAlloc by delegating to System")]
mod alloc;

#[cfg(feature = "count-alloc")]
pub use alloc::CountingAlloc;
pub use damage::{DAMAGE_CAPACITY, Damage};
pub use lru::{Lru, LruStats};
pub use units::{Bounds, PxRect, hit_px, line_px, px, round_step, snap};
