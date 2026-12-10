use crate::geom::{PxRect, px};
use crate::theme::Tone;
use crate::widget::{Access, PaintCx, Role, Widget};
use crate::widget::{Constraint, MeasureCx, Measured};

use super::{clamp01, fill_px, text_origin, trough, within};

const NOISE: f32 = 0.002;

pub struct LevelMeter {
    value: f32,
    name: String,
    warning: f32,
    urgent: f32,
    show_label: bool,
    show_value: bool,
    value_text: String,

    shown: String,
}

impl LevelMeter {
    pub fn new(name: impl Into<String>) -> LevelMeter {
        LevelMeter {
            value: 0.0,
            name: name.into(),
            warning: 0.75,
            urgent: 0.9,
            show_label: false,
            show_value: false,
            value_text: String::new(),
            shown: String::from("0%"),
        }
    }
    fn refresh_shown(&mut self) {
        use std::fmt::Write;
        self.shown.clear();
        if self.value_text.is_empty() {
            let _ = write!(self.shown, "{:.0}%", self.value * 100.0);
        } else {
            self.shown.push_str(&self.value_text);
        }
    }

    pub fn levels(mut self, warning: f32, urgent: f32) -> LevelMeter {
        self.set_levels(warning, urgent);
        self
    }
    pub fn set_levels(&mut self, warning: f32, urgent: f32) -> bool {
        let changed = (warning, urgent) != (self.warning, self.urgent);
        (self.warning, self.urgent) = (warning, urgent);
        changed
    }

    pub fn show_label(mut self, on: bool) -> LevelMeter {
        self.show_label = on;
        self
    }

    pub fn show_value(mut self, on: bool) -> LevelMeter {
        self.show_value = on;
        self
    }
    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn set_value(&mut self, v: f32) -> bool {
        let v = clamp01(v);
        let changed = (v - self.value).abs() > NOISE || (v != self.value && (v == 0.0 || v == 1.0));
        if changed {
            self.value = v;
            self.refresh_shown();
        }
        changed
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn set_name(&mut self, name: impl Into<String>) -> bool {
        let n = name.into();
        let changed = n != self.name;
        self.name = n;
        changed
    }

    pub fn set_value_text(&mut self, t: impl Into<String>) -> bool {
        let t = t.into();
        let changed = t != self.value_text;
        self.value_text = t;
        self.refresh_shown();
        changed
    }

    pub fn tone(&self) -> Tone {
        if self.value >= self.urgent {
            Tone::Urgent
        } else if self.value >= self.warning {
            Tone::Warning
        } else {
            Tone::Normal
        }
    }

    fn columns(
        &self,
        ts: &mut rot_text::TextSystem,
        th: &crate::Theme,
        look: &crate::Look,
        s: f32,
    ) -> (f32, f32, f32) {
        let st = th.text_style(look);
        let mut text_h: f32 = 0.0;
        let lw = if self.show_label {
            let l = ts.layout_cached(&self.name, st, None, s);
            text_h = text_h.max(l.height());
            l.width().ceil()
        } else {
            0.0
        };
        let vw = if self.show_value {
            let full = ts.layout_cached("100%", st, None, s).width().ceil();
            let l = ts.layout_cached(&self.shown, st, None, s);
            text_h = text_h.max(l.height());
            full.max(l.width().ceil())
        } else {
            0.0
        };
        (lw, vw, text_h.ceil())
    }
}

impl Widget for LevelMeter {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let look = cx.look(&cx.theme.meter);
        let (lw, vw, th) = self.columns(cx.text, cx.theme, &look, cx.scale);
        let bar_h = m.bar_h;
        let w =
            80.0 + if lw > 0.0 { lw + m.md } else { 0.0 } + if vw > 0.0 { vw + m.sm } else { 0.0 };
        Measured::from((w, bar_h.max(th)))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.meter);
        let m = cx.theme.metrics;
        let s = cx.scale;
        let (lw, vw, _) = self.columns(cx.text, cx.theme, &look, s);
        let p = cx.px;
        let x0 = if lw > 0.0 {
            p.x0 + px(lw + m.md, s)
        } else {
            p.x0
        };
        let x1 = if vw > 0.0 {
            p.x1 - px(vw + m.sm, s)
        } else {
            p.x1
        };
        let bh = px(m.bar_h, s).min(p.h());
        let y0 = p.y0 + (p.h() - bh) / 2;
        let bar_box = PxRect::new(x0, y0, x1.max(x0), y0 + bh);
        let inner = trough(cx, &look, bar_box);
        let w = fill_px(self.value, inner.w());
        if w > 0 {
            let col = match self.tone() {
                _ if cx.disabled => look.muted,
                Tone::Normal => cx.tone(&look, Tone::Accent),
                t => cx.tone(&look, t),
            };
            cx.painter
                .fill(PxRect::new(inner.x0, inner.y0, inner.x0 + w, inner.y1), col);
        }
        if self.show_label {
            let l = cx
                .text
                .layout_cached(&self.name, cx.theme.text_style(&look), None, s);
            let (x, y) = text_origin(within(p, s), p, 0, &l, s);
            cx.painter.text(cx.text, &l, x, y, look.fg);
        }
        if self.show_value {
            let l = cx
                .text
                .layout_cached(&self.shown, cx.theme.text_style(&look), None, s);
            let tw = crate::geom::px(l.width(), s);
            let (_, y) = text_origin(within(p, s), p, 0, &l, s);
            cx.painter.text(cx.text, &l, (p.x1 - tw) as f32, y, look.fg);
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Meter,
            label: Some(self.name.clone()),
            value: Some(self.shown.clone()),
            ..Access::default()
        }
    }
}
