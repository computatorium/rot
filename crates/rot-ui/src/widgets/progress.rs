use rot_text::TextLayout;

use crate::FrameTime;
use crate::geom::{PxRect, px};
use crate::widget::{Access, Constraint, Cx, MeasureCx, Measured, PaintCx, Role, Widget};

use super::{bar_with_text, clamp01, fill_px, trough};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sweep {
    phase: f32,
}

impl Sweep {
    pub(crate) fn phase(&self) -> f32 {
        self.phase
    }

    fn moving(indeterminate: bool, cx: &Cx<'_>) -> bool {
        indeterminate && cx.theme.tokens.motion.animates()
    }

    pub(crate) fn changed(&self, indeterminate: bool, cx: &mut Cx<'_>) {
        if Sweep::moving(indeterminate, cx) {
            cx.request_frame();
        }
    }

    pub(crate) fn frame(&mut self, indeterminate: bool, cx: &mut Cx<'_>, t: FrameTime) {
        if !Sweep::moving(indeterminate, cx) {
            return;
        }
        let sweep = f32::from(cx.theme.tokens.motion.sweep_ms.max(1)) / 1000.0;
        self.phase = (self.phase + t.dt.as_secs_f32() / sweep).rem_euclid(1.0);
        cx.repaint();
        cx.request_frame();
    }
}

pub struct Progress {
    value: f32,
    indeterminate: bool,
    sweep: Sweep,
    label: String,
}

impl Default for Progress {
    fn default() -> Self {
        Progress::new()
    }
}

impl Progress {
    pub fn new() -> Progress {
        Progress {
            value: 0.0,
            indeterminate: false,
            sweep: Sweep::default(),
            label: String::new(),
        }
    }

    pub fn indeterminate(mut self, on: bool) -> Progress {
        self.indeterminate = on;
        self
    }

    pub fn label(mut self, text: impl Into<String>) -> Progress {
        self.label = text.into();
        self
    }
    pub fn value(&self) -> f32 {
        self.value
    }

    pub fn set_value(&mut self, v: f32) -> bool {
        let v = clamp01(v);
        let changed = v != self.value;
        self.value = v;
        changed
    }
    pub fn is_indeterminate(&self) -> bool {
        self.indeterminate
    }
    pub fn set_indeterminate(&mut self, on: bool) -> bool {
        let changed = on != self.indeterminate;
        self.indeterminate = on;
        changed
    }
    pub fn text(&self) -> &str {
        &self.label
    }

    pub fn set_label(&mut self, text: impl Into<String>) -> bool {
        let t = text.into();
        let changed = t != self.label;
        self.label = t;
        changed
    }

    pub fn phase(&self) -> f32 {
        self.sweep.phase()
    }
}

pub(crate) fn paint_bar(
    cx: &mut PaintCx<'_, '_>,
    look: &crate::Look,
    area: PxRect,
    value: Option<f32>,
    phase: f32,
    text: Option<&TextLayout>,
) {
    let inner = trough(cx, look, area);
    let fill = if cx.disabled {
        look.muted
    } else {
        look.selection
    };
    let (fg, on) = (look.fg, look.selection_text);
    match value {
        Some(v) => {
            let w = fill_px(v, inner.w());
            let bar = PxRect::new(inner.x0, inner.y0, inner.x0 + w, inner.y1);
            bar_with_text(cx, inner, bar, fill, text, fg, on);
        }
        None if cx.theme.tokens.motion.animates() => {
            let bw = (inner.w() / 4).max(1);
            let x0 = inner.x0 - bw + crate::geom::px(phase * (inner.w() + bw) as f32, 1.0);
            let bar = PxRect::new(x0, inner.y0, x0 + bw, inner.y1);
            bar_with_text(cx, inner, bar, fill, text, fg, on);
        }
        None => {
            let sw = px(cx.theme.metrics.sm, cx.scale).max(1);
            let mut x = inner.x0;
            while x < inner.x1 {
                cx.painter.fill(
                    PxRect::new(x, inner.y0, (x + sw).min(inner.x1), inner.y1),
                    fill,
                );
                x += 2 * sw;
            }
            bar_with_text(cx, inner, PxRect::default(), fill, text, fg, on);
        }
    }
}

impl Widget for Progress {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let h = if self.label.is_empty() {
            m.bar_h
        } else {
            m.control_h
        };
        Measured::from((m.control_h * 6.0, h))
    }

    fn changed(&mut self, cx: &mut Cx<'_>) {
        self.sweep.changed(self.indeterminate, cx);
    }

    fn frame(&mut self, cx: &mut Cx<'_>, t: FrameTime) {
        self.sweep.frame(self.indeterminate, cx, t);
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.meter);
        let value = (!self.indeterminate).then_some(self.value);
        let text = if self.label.is_empty() {
            None
        } else {
            Some(
                cx.text
                    .layout_cached(&self.label, cx.theme.text_style(&look), None, cx.scale),
            )
        };
        let px = cx.px;
        paint_bar(cx, &look, px, value, self.sweep.phase(), text.as_deref());
    }

    fn access(&self) -> Access {
        Access {
            role: Role::ProgressIndicator,
            label: (!self.label.is_empty()).then(|| self.label.clone()),
            value: (!self.indeterminate).then(|| format!("{:.0}%", self.value * 100.0)),
            ..Access::default()
        }
    }
}
