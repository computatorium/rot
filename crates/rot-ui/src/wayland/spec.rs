//! What to open: toplevel or layer-shell placement.

use sctk::shell::wlr_layer::{self, KeyboardInteractivity, LayerSurface};
use smithay_client_toolkit as sctk;

/// Which edges a layer surface is anchored to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

/// Keyboard interactivity of a layer surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardMode {
    None,
    /// Takes the keyboard while mapped (launchers, lock-like overlays).
    #[default]
    Exclusive,
    OnDemand,
}

/// A size relative to the output, resolved when the output is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    Px(u32),
    /// `fraction` of the output's logical size, clamped.
    Output {
        fraction: f32,
        min: u32,
        max: u32,
    },
    /// The UI's preferred size at the resolved width (height only).
    Content {
        max: u32,
    },
}

impl Extent {
    pub(super) fn resolve(self, output: i32) -> u32 {
        match self {
            Extent::Px(v) => v,
            Extent::Output { fraction, min, max } => {
                (crate::geom::px(output.max(0) as f32 * fraction, 1.0) as u32)
                    .clamp(min, max.max(min))
            }
            Extent::Content { max } => max,
        }
    }
}

/// Layer-shell placement.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerSpec {
    pub namespace: String,
    pub layer: wlr_layer::Layer,
    pub anchor: Anchor,
    pub width: Extent,
    pub height: Extent,
    /// Distance from the top output edge (with `anchor.top`).
    pub margin_top: Extent,
    /// Distances from the other edges (with the matching anchors).
    pub margin_right: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
    pub keyboard: KeyboardMode,
    pub exclusive_zone: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceKind {
    Toplevel { width: u32, height: u32 },
    Layer(LayerSpec),
}

/// What to open.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowSpec {
    pub title: String,
    pub app_id: String,
    pub kind: SurfaceKind,
}

impl WindowSpec {
    pub fn toplevel(title: &str, app_id: &str, width: u32, height: u32) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: app_id.into(),
            kind: SurfaceKind::Toplevel { width, height },
        }
    }

    pub fn layer(title: &str, spec: LayerSpec) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: spec.namespace.clone(),
            kind: SurfaceKind::Layer(spec),
        }
    }
}

/// Everything of a layer spec the compositor is told besides size and
/// margins.
pub(super) fn apply_layer(l: &LayerSurface, ls: &LayerSpec) {
    let mut a = wlr_layer::Anchor::empty();
    if ls.anchor.top {
        a |= wlr_layer::Anchor::TOP;
    }
    if ls.anchor.bottom {
        a |= wlr_layer::Anchor::BOTTOM;
    }
    if ls.anchor.left {
        a |= wlr_layer::Anchor::LEFT;
    }
    if ls.anchor.right {
        a |= wlr_layer::Anchor::RIGHT;
    }
    l.set_anchor(a);
    l.set_layer(ls.layer);
    l.set_keyboard_interactivity(match ls.keyboard {
        KeyboardMode::None => KeyboardInteractivity::None,
        KeyboardMode::Exclusive => KeyboardInteractivity::Exclusive,
        KeyboardMode::OnDemand => KeyboardInteractivity::OnDemand,
    });
    l.set_exclusive_zone(ls.exclusive_zone);
}
