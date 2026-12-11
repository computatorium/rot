use rot_ui::geom::{PxRect, px};
use rot_ui::{Constraint, MeasureCx, Measured, PaintCx, Rgba, TextRole, Tone, Widget};

const COUNT_HEIGHT: f32 = 0.3;
const DOT: f32 = 0.45;

#[derive(Default)]
pub struct Overlay {
    flash: bool,
    count: Option<u32>,
    timer: Option<String>,
}

impl Overlay {
    pub fn set_flash(&mut self, on: bool) -> bool {
        let changed = self.flash != on;
        self.flash = on;
        changed
    }

    pub fn set_count(&mut self, n: Option<u32>) -> bool {
        let changed = self.count != n;
        self.count = n;
        changed
    }

    pub fn set_timer(&mut self, t: Option<String>) -> bool {
        let changed = self.timer != t;
        self.timer = t;
        changed
    }
}

fn lighter(a: Rgba, b: Rgba) -> Rgba {
    if a.luminance() >= b.luminance() { a } else { b }
}

impl Widget for Overlay {
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::default()
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let colors = cx.theme.tokens.colors.clone();
        let m = cx.theme.metrics;
        let s = cx.scale;
        if self.flash {
            cx.painter
                .fill(cx.px, lighter(colors.background, colors.text));
            return;
        }
        if let Some(n) = self.count {
            let mut style = cx.theme.role_style(TextRole::Heading).clone();
            style.size = cx.bounds.h() * COUNT_HEIGHT;
            let layout = cx.text.layout(&n.to_string(), &style, None, s);
            let pad = px(m.xl, s);
            let (w, h) = (
                layout.width().ceil() as i32 + pad * 2,
                layout.height().ceil() as i32 + pad,
            );
            let x0 = cx.px.x0 + (cx.px.w() - w) / 2;
            let y0 = cx.px.y0 + (cx.px.h() - h) / 2;
            cx.painter
                .fill(PxRect::new(x0, y0, x0 + w, y0 + h), colors.background);
            cx.painter.text(
                cx.text,
                &layout,
                (x0 + pad) as f32,
                (y0 + pad / 2) as f32,
                colors.text,
            );
        }
        if let Some(t) = &self.timer {
            let look = cx.look(&cx.theme.label);
            let style = cx.theme.role_style(TextRole::Mono).clone();
            let layout = cx.text.layout(t, &style, None, s);
            let (sm, md) = (px(m.sm, s), px(m.md, s));
            let dot = px(layout.height() * DOT, s);
            let (w, h) = (
                sm + dot + sm + layout.width().ceil() as i32 + sm,
                layout.height().ceil() as i32 + sm,
            );
            let (x0, y0) = (cx.px.x0 + md, cx.px.y0 + md);
            cx.painter
                .fill(PxRect::new(x0, y0, x0 + w, y0 + h), colors.background);
            let dy = y0 + (h - dot) / 2;
            cx.painter.fill(
                PxRect::new(x0 + sm, dy, x0 + sm + dot, dy + dot),
                cx.tone(&look, Tone::Urgent),
            );
            cx.painter.text(
                cx.text,
                &layout,
                (x0 + sm + dot + sm) as f32,
                (y0 + sm / 2) as f32,
                colors.text,
            );
        }
    }
}
