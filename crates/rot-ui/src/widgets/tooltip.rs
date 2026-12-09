use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::px;
use crate::popup::{Adjust, PopupContent, PopupSpec, Side, WidgetPopup};
use crate::widget::{Access, PaintCx, Role, Widget};

use super::{text_origin, within};

/// The popup content of a tooltip: a framed text panel. Tooltips are set
/// per widget with [`crate::Ui::set_tooltip`]; the tree shows one (a timer
/// of [`crate::Ui::sync_tooltip`]) after the pointer rested on the widget
/// for [`crate::theme::tooltip_delay_ms`] and hides it on movement, press
/// or key.
pub struct TooltipPanel {
    text: String,
    cache: Option<TextLayout>,
}

impl TooltipPanel {
    pub fn new(text: impl Into<String>) -> TooltipPanel {
        TooltipPanel {
            text: text.into(),
            cache: None,
        }
    }

    fn layout(&mut self, cx_text: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.cache.as_ref().is_none_or(|l| l.scale() != scale) {
            let st = theme.text_style(&theme.tooltip);
            // One line unless the text is long.
            let max = theme.metrics.control_h * 12.0;
            self.cache = Some(cx_text.layout(&self.text, st, Some(max), scale));
        }
    }
}

impl Widget for TooltipPanel {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.layout(cx.text, cx.theme, cx.scale);
        let look = cx.look(&cx.theme.tooltip);
        let Some(l) = self.cache.as_ref() else {
            return Measured::from((0.0, 0.0));
        };
        let b = cx.theme.metrics.border;
        Measured::from((
            l.width().ceil() + 2.0 * look.pad_x + 2.0 * b,
            l.height().ceil() + 2.0 * look.pad_y + 2.0 * b,
        ))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.tooltip);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let bw = cx.line(cx.theme.metrics.border);
        cx.painter.frame(cx.px, bw, look.border);
        self.layout(cx.text, cx.theme, cx.scale);
        let Some(l) = self.cache.as_ref() else {
            return;
        };
        let (x, y) = text_origin(
            within(cx.px, cx.scale),
            cx.px,
            bw + px(look.pad_x, cx.scale),
            l,
            cx.scale,
        );
        cx.painter.text(cx.text, l, x, y, look.fg);
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Tooltip,
            label: Some(self.text.clone()),
            ..Access::default()
        }
    }
}

/// Popup request for a tooltip under `anchor` (logical, surface coords).
pub(crate) fn tooltip_popup(text: &str, anchor: crate::Bounds) -> PopupSpec {
    let content: Box<dyn PopupContent> = WidgetPopup::boxed(TooltipPanel::new(text));
    PopupSpec {
        anchor_rect: anchor,
        anchor: Side::BottomLeft,
        gravity: Side::BottomRight,
        adjust: Adjust::ALL,
        offset: (0, 4),
        min_width: 0.0,
        grab: false,
        content,
    }
}
