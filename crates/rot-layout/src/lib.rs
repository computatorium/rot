//! Window-management semantics and geometry for `rot-wm`.
//!
//! The compositor is a thin shell: it owns surfaces, input and rendering;
//! this crate owns *what goes where*. Everything here is pure and
//! deterministic — no I/O, clock, randomness or global state — so every
//! behaviour is a plain function of its inputs. See `docs/ARCHITECTURE.md`
//! ("Layout").
//!
//! # Layers
//!
//! - [`geom`]: logical [`Rect`] (f64) and physical [`PxRect`] (i32), and
//!   [`snap`], which rounds *edges* (never sizes) so rectangles sharing a
//!   logical edge share a physical pixel at any scale.
//! - [`layout`]: automatic tiling layouts as values of [`Layout`];
//!   [`arrange`] / [`arrange_px`] map `n` windows into an area. Gaps are
//!   applied after partitioning, so tiles + gaps fill the area exactly.
//! - [`tree`]: i3/sway-style manual [`Tree`] of splits, tabs and stacks.
//! - [`rules`]: window rules with glob-lite [`Pattern`]s, applied all-match
//!   in order (later rules override earlier ones field by field).
//! - [`floating`]: placement strategies, edge snapping and clamping.
//! - [`state`]: the window-manager [`State`] — outputs, tags, windows,
//!   focus — and [`State::arrange`], which yields one [`Placement`] per
//!   window: the only thing the compositor needs per commit.
//!
//! # Model
//!
//! Workspaces *are* tags (dwm/awesome): each output owns up to 32 tags
//! (a [`Tags`] bitmask), each with its own name, layout mode and params. A
//! window lives on one output and carries a tag mask (it may be on several
//! tags); an output shows every window whose mask intersects its visible
//! tags. Viewing a single tag is a classic workspace switch; viewing several
//! merges them. Outputs sharing a group id switch tags together.

#![warn(missing_docs)]

pub mod floating;
pub mod geom;
pub mod layout;
pub mod rules;
pub mod state;
pub mod tree;

pub use floating::{Position, clamp_visible, place, snap_floating};
pub use geom::{Dir, Orient, Point, PxRect, Rect, snap};
pub use layout::{Layout, LayoutParams, Side, arrange, arrange_px};
pub use rules::{
    Pattern, Rule, RuleActions, RuleMatch, Subject, WindowKind, default_rules, resolve,
};
pub use state::{LayoutMode, Output, Placement, State, TagState, Tags, Window, WindowProps};
pub use tree::{ContainerKind, Header, Node, Tree, TreeLayout, TreeParams, TreeWindow};

/// A window, as identified by the compositor. Never reused while alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WindowId(pub u64);

/// An output (monitor), as identified by the compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OutputId(pub u32);
