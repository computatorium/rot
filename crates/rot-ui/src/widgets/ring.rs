use std::time::{Duration, Instant};

use crate::FrameTime;
use crate::geom::{PxRect, px};
use crate::theme::Tone;
use crate::widget::{Access, Constraint, Cx, MeasureCx, Measured, PaintCx, Role, Widget};

const SEGMENTS: usize = 96;

pub struct Ring {
    period: Duration,
    deadline: Option<Instant>,
    tone: Tone,
    label: String,
}

impl Default for Ring {
    fn default() -> Self {
        Ring::new()
    }
}

impl Ring {
    pub fn new() -> Ring {
        Ring {
            period: Duration::from_secs(30),
            deadline: None,
            tone: Tone::Accent,
            label: String::new(),
        }
    }

    pub fn tone(mut self, tone: Tone) -> Ring {
        self.tone = tone;
        self
    }

    pub fn label(mut self, text: &str) -> Ring {
        self.label = text.to_string();
        self
    }

    pub fn set_tone(&mut self, tone: Tone) -> bool {
        let changed = self.tone != tone;
        self.tone = tone;
        changed
    }

    pub fn set_label(&mut self, text: &str) -> bool {
        if self.label == text {
            return false;
        }
        self.label = text.to_string();
        true
    }

    pub fn set_period(&mut self, period: Duration) -> bool {
        let period = period.max(Duration::from_millis(1));
        let changed = self.period != period;
        self.period = period;
        changed
    }

    pub fn set_deadline(&mut self, deadline: Instant) -> bool {
        let changed = self.deadline != Some(deadline);
        self.deadline = Some(deadline);
        changed
    }

    pub fn clear(&mut self) -> bool {
        self.deadline.take().is_some()
    }

    fn remaining(&self, now: Instant) -> f32 {
        let Some(d) = self.deadline else { return 0.0 };
        let left = d.saturating_duration_since(now);
        (left.as_secs_f32() / self.period.as_secs_f32()).clamp(0.0, 1.0)
    }

    fn running(&self) -> bool {
        self.deadline.is_some_and(|d| d > Instant::now())
    }
}

fn arc(cx: f32, cy: f32, r: f32, fraction: f32) -> Option<tiny_skia::Path> {
    let steps = ((SEGMENTS as f32 * fraction).ceil() as usize).max(1);
    let sweep = std::f32::consts::TAU * fraction;
    let mut pb = tiny_skia::PathBuilder::new();
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + sweep * i as f32 / steps as f32;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.finish()
}

impl Widget for Ring {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.label);
        let line = cx
            .text
            .layout_cached("Ag", cx.theme.text_style(&look), None, cx.scale)
            .height();
        let d = cx
            .theme
            .metrics
            .control_h
            .max(line + 2.0 * cx.theme.metrics.sm);
        Measured::from((d, d))
    }

    fn changed(&mut self, cx: &mut Cx<'_>) {
        if self.running() {
            cx.request_frame();
        }
        cx.repaint();
    }

    fn frame(&mut self, cx: &mut Cx<'_>, t: FrameTime) {
        cx.repaint();
        if self.deadline.is_some_and(|d| d > t.now) {
            cx.request_frame();
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.label);
        let area = cx.px;
        let side = area.w().min(area.h());
        let stroke = px(cx.theme.metrics.xs, cx.scale).max(1);
        let (x0, y0) = (
            area.x0 + (area.w() - side) / 2,
            area.y0 + (area.h() - side) / 2,
        );
        let square = PxRect::new(x0, y0, x0 + side, y0 + side);
        let r = (side as f32 - stroke as f32) / 2.0;
        let c = side as f32 / 2.0;
        if let Some(track) = tiny_skia::PathBuilder::from_circle(c, c, r) {
            cx.painter
                .path(square, &track, look.muted, Some(stroke as f32));
        }
        let fraction = self.remaining(Instant::now());
        if fraction > 0.0
            && let Some(p) = arc(c, c, r, fraction)
        {
            let colour = if cx.disabled {
                look.muted
            } else {
                cx.theme.tone(&look, self.tone)
            };
            cx.painter.path(square, &p, colour, Some(stroke as f32));
        }
        if !self.label.is_empty() {
            let l = cx
                .text
                .layout_cached(&self.label, cx.theme.text_style(&look), None, cx.scale);
            let tw = px(l.width(), cx.scale);
            let (x, y) =
                super::text_origin(cx.bounds, cx.px, ((area.w() - tw) / 2).max(0), &l, cx.scale);
            cx.painter.text(cx.text, &l, x, y, look.fg);
        }
    }

    fn access(&self) -> Access {
        Access {
            role: Role::ProgressIndicator,
            label: (!self.label.is_empty()).then(|| self.label.clone()),
            ..Access::default()
        }
    }
}
