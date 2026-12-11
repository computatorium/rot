use crate::geom::{Bounds, px, snap};
use crate::theme::Look;
use crate::widget::PaintCx;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Empty {
    text: String,
    hint: Option<String>,
    icon: Option<String>,
}

impl Empty {
    pub fn new(text: impl Into<String>) -> Empty {
        Empty {
            text: text.into(),
            hint: None,
            icon: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Empty {
        self.hint = Some(hint.into());
        self
    }

    pub fn icon(mut self, name: impl Into<String>) -> Empty {
        self.icon = Some(name.into());
        self
    }

    pub(crate) fn paint(&self, cx: &mut PaintCx<'_, '_>, look: &Look, area: Bounds) {
        let m = cx.theme.metrics;
        let s = cx.scale;
        let wrap = (area.w() - 2.0 * m.lg).max(m.control_h);
        let style = cx.theme.text_style(look);
        let title = cx.text.layout_cached(&self.text, style, Some(wrap), s);
        let hint = self
            .hint
            .as_deref()
            .map(|h| cx.text.layout_cached(h, style, Some(wrap), s));
        let icon = self.icon.as_deref().map(|name| (name, m.icon_lg));
        let mut total = title.height();
        if let Some((_, size)) = icon {
            total += size + m.sm;
        }
        if let Some(h) = &hint {
            total += m.xs + h.height();
        }
        let clip = cx.painter.clip();
        let zone = snap(area, s);
        cx.painter.set_clip(clip.intersect(&zone));
        let mut y = area.y0 + ((area.h() - total) / 2.0).max(0.0);
        if let Some((name, size)) = icon {
            let side = px(size, s);
            let x0 = px(area.x0 + (area.w() - size) / 2.0, s);
            let top = px(y, s);
            let dest = crate::geom::PxRect::new(x0, top, x0 + side, top + side);
            super::paint_icon(cx, Some(name), None, size, dest, Some(look.muted), look.fg);
            y += size + m.sm;
        }
        let x = px(area.x0 + (area.w() - title.width()) / 2.0, s);
        cx.painter
            .text(cx.text, &title, x as f32, px(y, s) as f32, look.muted);
        y += title.height();
        if let Some(h) = &hint {
            y += m.xs;
            let x = px(area.x0 + (area.w() - h.width()) / 2.0, s);
            cx.painter
                .text(cx.text, h, x as f32, px(y, s) as f32, look.muted);
        }
        cx.painter.set_clip(clip);
    }
}
