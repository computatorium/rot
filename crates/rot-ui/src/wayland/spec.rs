use sctk::shell::wlr_layer::{self, KeyboardInteractivity, LayerSurface};
use smithay_client_toolkit as sctk;

pub(super) const MAX_SCREEN_FRACTION: f32 = 0.85;

pub(super) fn screen_cap(extent: i32) -> u32 {
    ((extent.max(1) as f32 * MAX_SCREEN_FRACTION) as u32).max(1)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyboardMode {
    None,

    #[default]
    Exclusive,
    OnDemand,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    Px(u32),

    Output { fraction: f32, min: u32, max: u32 },

    Content { max: u32 },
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

#[derive(Clone, Debug, PartialEq)]
pub struct LayerSpec {
    pub namespace: String,
    pub layer: wlr_layer::Layer,
    pub anchor: Anchor,
    pub width: Extent,
    pub height: Extent,

    pub margin_top: Extent,

    pub margin_right: i32,
    pub margin_bottom: i32,
    pub margin_left: i32,
    pub keyboard: KeyboardMode,
    pub exclusive_zone: i32,
    pub opaque: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceKind {
    Toplevel { width: u32, height: u32 },
    Layer(LayerSpec),
    Lock,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowSpec {
    pub title: String,
    pub app_id: String,
    pub kind: SurfaceKind,
    pub tag: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowSize {
    Compact,
    Standard,
    Wide,
    Large,
}

impl WindowSize {
    fn extent(self, m: &crate::Metrics) -> (u32, u32) {
        let (w, h) = m.windows.get(self as usize).copied().unwrap_or_default();
        (rot_base::px(w, 1.0) as u32, rot_base::px(h, 1.0) as u32)
    }
}

impl WindowSpec {
    pub fn sized(ui: &crate::Ui, title: &str, app_id: &str, size: WindowSize) -> WindowSpec {
        let slug = app_slug(app_id);
        let (width, height) = rot_core::viewstate::ViewState::load(&slug)
            .window
            .unwrap_or_else(|| size.extent(&ui.theme().metrics));
        WindowSpec::toplevel(title, app_id, width, height)
    }

    pub fn toplevel(title: &str, app_id: &str, width: u32, height: u32) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: app_id.into(),
            kind: SurfaceKind::Toplevel { width, height },
            tag: None,
        }
    }

    pub fn tagged(mut self, tag: impl Into<String>) -> WindowSpec {
        self.tag = Some(tag.into());
        self
    }

    pub fn lock(title: &str, app_id: &str) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: app_id.into(),
            kind: SurfaceKind::Lock,
            tag: None,
        }
    }

    pub fn layer(title: &str, spec: LayerSpec) -> WindowSpec {
        WindowSpec {
            title: title.into(),
            app_id: spec.namespace.clone(),
            kind: SurfaceKind::Layer(spec),
            tag: None,
        }
    }
}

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

pub(super) fn app_slug(app_id: &str) -> String {
    app_id
        .rsplit('.')
        .next()
        .unwrap_or(app_id)
        .to_ascii_lowercase()
}
