use rot_ui::{Anchor, Bounds, Extent, KeyboardMode, Layer, LayerSpec, Metrics, SurfaceId, Ui};

use crate::bar;
use crate::overlay::spec;
use crate::quick::{Cx, Pane, View};

const NAMESPACE: &str = "rot-shell-popover";

pub struct Popover {
    pub surface: SurfaceId,
    pub view: View,
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left(i32),
    Right(i32),
}

impl Edge {
    pub fn under(area: Bounds, bar_width: f32) -> Edge {
        if area.x0 + area.x1 < bar_width {
            Edge::Left(bar::logical(area.x0))
        } else {
            Edge::Right(bar::logical(bar_width - area.x1))
        }
    }
}

pub fn spec_for(m: &Metrics, bar_h: u32, bottom: bool, edge: Edge, max_h: u32) -> LayerSpec {
    let gap = bar::logical(m.sm);
    let below = i32::try_from(bar_h).unwrap_or(0);
    let (left, x) = match edge {
        Edge::Left(x) => (true, x),
        Edge::Right(x) => (false, x),
    };
    let x = x.max(gap);
    LayerSpec {
        margin_top: Extent::Px(if bottom { 0 } else { bar_h }),
        margin_bottom: if bottom { below } else { 0 },
        margin_left: if left { x } else { 0 },
        margin_right: if left { 0 } else { x },
        ..spec(
            NAMESPACE,
            Layer::Overlay,
            Anchor {
                top: !bottom,
                bottom,
                left,
                right: !left,
            },
            Extent::Px(bar::logical_u32(m.dialog_narrow)),
            Extent::Content {
                max: max_h.saturating_sub(bar_h),
            },
            KeyboardMode::Exclusive,
        )
    }
}

impl Popover {
    pub fn build(tokens: &rot_ui::Tokens, pane: Pane, cx: &Cx) -> (Ui, View) {
        let mut ui = Ui::new(tokens);
        let mut view = View::new(pane);
        view.sync(&mut ui, cx);
        (ui, view)
    }

    pub fn pane(&self) -> Pane {
        self.view.pane()
    }
}
