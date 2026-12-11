#![forbid(unsafe_code)]
pub mod floating;
pub mod geom;
pub mod layout;
pub mod rules;
pub mod state;
pub mod tree;

pub use floating::{Position, Snap, clamp_visible, place, snap_floating};
pub use geom::{Dir, Orient, Point, PxRect, Rect, snap};
pub use layout::{Layout, LayoutParams, Side, arrange, arrange_px};
pub use rules::{
    Pattern, Rule, RuleActions, RuleMatch, Subject, WindowKind, default_rules, resolve,
};
pub use state::{
    LayoutMode, Output, Placement, Remembered, State, TagState, Tags, Window, WindowProps,
};
pub use tree::{ContainerKind, Header, Node, Tree, TreeLayout, TreeParams, TreeWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WindowId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OutputId(pub u32);
