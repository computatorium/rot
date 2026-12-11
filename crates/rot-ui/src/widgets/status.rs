use crate::FrameTime;
use crate::widget::{Constraint, MeasureCx, Measured};

use crate::geom::{Bounds, PxRect, px};
use crate::theme::Tone;
use crate::ui::Ui;
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Id, Input, PaintCx, Role, Widget};

use super::progress::{Sweep, paint_bar};
use super::{control_frame_ring, text_origin, within};

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressState {
    pub label: String,

    pub fraction: Option<f32>,

    pub cancellable: bool,
}

impl ProgressState {
    pub fn new(label: impl Into<String>, fraction: Option<f32>) -> ProgressState {
        ProgressState {
            label: label.into(),
            fraction,
            cancellable: true,
        }
    }
    pub fn cancellable(mut self, on: bool) -> ProgressState {
        self.cancellable = on;
        self
    }
}

const CANCEL: &str = "Cancel";

pub struct StatusBar {
    message: Option<(String, Tone)>,
    fields: Vec<(String, String)>,
    progress: Option<ProgressState>,
    sweep: Sweep,

    cancel: Option<PxRect>,
    cancel_b: Option<Bounds>,
    cancel_hover: bool,
    cancel_pressed: bool,
    expiry: Option<Expiry>,
}

#[derive(Clone, Copy)]
enum Expiry {
    After(std::time::Duration),
    Armed(crate::TimerId),
}

impl Default for StatusBar {
    fn default() -> Self {
        StatusBar::new()
    }
}

impl StatusBar {
    pub fn new() -> StatusBar {
        StatusBar {
            message: None,
            fields: Vec::new(),
            progress: None,
            sweep: Sweep::default(),
            cancel: None,
            cancel_b: None,
            cancel_hover: false,
            cancel_pressed: false,
            expiry: None,
        }
    }
    pub fn message(&self) -> Option<(&str, Tone)> {
        self.message.as_ref().map(|(t, tone)| (t.as_str(), *tone))
    }

    pub fn set_message(&mut self, text: impl Into<String>, tone: Tone) -> bool {
        self.expiry = None;
        let m = Some((text.into(), tone));
        let changed = m != self.message;
        self.message = m;
        changed
    }
    pub fn set_message_for(
        &mut self,
        text: impl Into<String>,
        tone: Tone,
        lifetime: std::time::Duration,
    ) -> bool {
        self.expiry = Some(Expiry::After(lifetime));
        self.message = Some((text.into(), tone));
        true
    }

    pub fn clear_message(&mut self) -> bool {
        self.expiry = None;
        self.message.take().is_some()
    }

    pub fn clear_message_if(&mut self, text: &str) -> bool {
        if self.message.as_ref().is_some_and(|(t, _)| t == text) {
            self.message = None;
            return true;
        }
        false
    }
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, t)| t.as_str())
    }

    pub fn set_field(&mut self, key: &str, text: impl Into<String>) -> bool {
        let text = text.into();
        let at = self.fields.iter().position(|(k, _)| k == key);
        match (at, text.is_empty()) {
            (Some(i), true) => {
                self.fields.remove(i);
                true
            }
            (Some(i), false) => match self.fields.get_mut(i) {
                Some(f) if f.1 != text => {
                    f.1 = text;
                    true
                }
                _ => false,
            },
            (None, false) => {
                self.fields.push((key.to_string(), text));
                true
            }
            _ => false,
        }
    }
    pub fn progress(&self) -> Option<&ProgressState> {
        self.progress.as_ref()
    }

    pub fn set_progress(&mut self, p: Option<ProgressState>) -> bool {
        let p = p.map(|mut p| {
            p.fraction = p.fraction.map(super::clamp01);
            p
        });
        let changed = p != self.progress;
        if p.as_ref().is_none_or(|p| !p.cancellable) {
            self.cancel_hover = false;
            self.cancel_pressed = false;
        }
        self.progress = p;
        changed
    }
    fn sweeping(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| p.fraction.is_none())
    }

    fn on_cancel(&self, x: f32, y: f32, s: f32) -> bool {
        let (x, y) = (crate::geom::hit_px(x, s), crate::geom::hit_px(y, s));
        self.cancel
            .is_some_and(|r| x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1)
    }
}

impl Widget for StatusBar {
    fn changed(&mut self, cx: &mut Cx<'_>) {
        self.sweep.changed(self.sweeping(), cx);
        if let Some(Expiry::After(lifetime)) = self.expiry {
            self.expiry = Some(Expiry::Armed(cx.set_timer(lifetime)));
        }
    }

    fn timer(&mut self, cx: &mut Cx<'_>, id: crate::TimerId) {
        if matches!(self.expiry, Some(Expiry::Armed(armed)) if armed == id) {
            self.expiry = None;
            self.message = None;
            cx.repaint();
        }
    }

    fn frame(&mut self, cx: &mut Cx<'_>, t: FrameTime) {
        self.sweep.frame(self.sweeping(), cx, t);
    }

    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        Measured::from((m.control_h * 4.0, m.control_h + m.border))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.status);
        let blook = cx.look(&cx.theme.button);
        let mlook = cx.look(&cx.theme.meter);
        let m = cx.theme.metrics;
        let s = cx.scale;
        let p = cx.px;
        if let Some(bg) = look.bg {
            cx.painter.fill(p, bg);
        }
        let lw = cx.line(m.border);
        cx.painter
            .fill(PxRect::new(p.x0, p.y0, p.x1, p.y0 + lw), look.border);
        let row = PxRect::new(p.x0, p.y0 + lw, p.x1, p.y1);
        let pad = px(look.pad_x, s);
        let (sm, xs) = (px(m.sm, s), px(m.xs, s));

        let mut x = row.x1 - pad;
        for (_, text) in self.fields.iter().rev() {
            let l = cx
                .text
                .layout_cached(text, cx.theme.text_style(&look), None, s);
            let w = crate::geom::px(l.width(), s);
            let (_, y) = text_origin(row, 0, &l);
            cx.painter.text(cx.text, &l, (x - w) as f32, y, look.fg);
            x -= w + sm;
            cx.painter.fill(
                PxRect::new(x - lw, row.y0 + xs, x, row.y1 - xs),
                look.border,
            );
            x -= lw + sm;
        }
        self.cancel = None;
        self.cancel_b = None;
        if let Some(pr) = &self.progress {
            let ch = row.h() - 2 * xs;
            if pr.cancellable {
                let l = cx
                    .text
                    .layout_cached(CANCEL, cx.theme.text_style(&blook), None, s);
                let w = crate::geom::px(l.width(), s) + 2 * px(blook.pad_x, s);
                let r = PxRect::new(x - w, row.y0 + xs, x, row.y0 + xs + ch);
                let down = self.cancel_pressed && self.cancel_hover;
                let bg = if down {
                    blook.bg_pressed
                } else if self.cancel_hover {
                    blook.bg_hover
                } else {
                    blook.bg
                };
                if let Some(bg) = bg {
                    cx.painter.fill(r, bg);
                }
                control_frame_ring(cx, &blook, r, down, false);
                let tw = crate::geom::px(l.width(), s);
                let (tx, ty) = text_origin(r, (r.w() - tw) / 2, &l);
                cx.painter.text(cx.text, &l, tx, ty, blook.fg);
                self.cancel = Some(r);
                self.cancel_b = Some(within(r, s));
                x = r.x0 - sm;
            }
            let bw = px(m.control_h * 5.0, s);
            let bh = px(m.bar_h, s).min(row.h());
            let by = row.y0 + (row.h() - bh) / 2;
            let bar = PxRect::new(x - bw, by, x, by + bh);
            paint_bar(cx, &mlook, bar, pr.fraction, self.sweep.phase(), None);
            x = bar.x0 - sm;
            if !pr.label.is_empty() {
                let l = cx
                    .text
                    .layout_cached(&pr.label, cx.theme.text_style(&look), None, s);
                let w = crate::geom::px(l.width(), s);
                let (_, y) = text_origin(row, 0, &l);
                cx.painter.text(cx.text, &l, (x - w) as f32, y, look.fg);
                x -= w + sm;
            }
        }
        if let Some((text, tone)) = &self.message {
            let c = cx.tone(&look, *tone);
            let clip = cx.painter.clip();
            let room = PxRect::new(row.x0 + pad, row.y0, x.max(row.x0 + pad), row.y1);
            cx.painter.set_clip(clip.intersect(&room));
            let l = cx
                .text
                .layout_cached(text, cx.theme.text_style(&look), None, s);
            let (tx, ty) = text_origin(row, pad, &l);
            cx.painter.text(cx.text, &l, tx, ty, c);
            cx.painter.set_clip(clip);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                let over = self.on_cancel(*x, *y, cx.scale);
                if over != self.cancel_hover {
                    self.cancel_hover = over;
                    cx.repaint();
                }
                over
            }
            Input::PointerLeave => {
                if self.cancel_hover {
                    self.cancel_hover = false;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if self.on_cancel(*x, *y, cx.scale) => {
                self.cancel_pressed = true;
                self.cancel_hover = true;
                cx.repaint();
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if self.cancel_pressed => {
                self.cancel_pressed = false;
                if self.on_cancel(*x, *y, cx.scale) {
                    cx.emit(Event::Clicked(cx.id));
                }
                cx.repaint();
                true
            }
            _ => false,
        }
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn access(&self) -> Access {
        let mut parts: Vec<String> = Vec::new();
        if let Some(p) = &self.progress {
            parts.push(match p.fraction {
                Some(f) => format!("{} {:.0}%", p.label, f * 100.0),
                None => p.label.clone(),
            });
        }
        parts.extend(self.fields.iter().map(|(_, t)| t.clone()));

        let items = self
            .cancel_b
            .map(|b| vec![(CANCEL.to_string(), false, b)])
            .unwrap_or_default();
        Access {
            role: Role::Status,
            label: self.message.as_ref().map(|(t, _)| t.clone()),
            value: (!parts.is_empty()).then(|| parts.join(", ")),
            items,
            ..Access::default()
        }
    }
}

const SAY_LIFETIME: std::time::Duration = std::time::Duration::from_secs(6);

const PROBLEM_LIFETIME: std::time::Duration = std::time::Duration::from_secs(12);

pub trait StatusReport {
    fn status_bar(&self) -> Id<StatusBar>;

    fn say(&self, ui: &mut Ui, text: impl Into<String>) {
        let text = one_line(&text.into());
        ui.update(self.status_bar(), |s| {
            s.set_message_for(text, Tone::Normal, SAY_LIFETIME)
        });
    }

    fn problem(&self, ui: &mut Ui, text: impl Into<String>) {
        let text = one_line(&text.into());
        ui.update(self.status_bar(), |s| {
            s.set_message_for(text, Tone::Urgent, PROBLEM_LIFETIME)
        });
    }

    fn instruct(&self, ui: &mut Ui, text: impl Into<String>) {
        let text = one_line(&text.into());
        ui.update(self.status_bar(), |s| s.set_message(text, Tone::Normal));
    }

    fn clear_status(&self, ui: &mut Ui) {
        ui.update(self.status_bar(), StatusBar::clear_message);
    }

    fn withdraw(&self, ui: &mut Ui, text: &str) {
        let text = one_line(text);
        ui.update(self.status_bar(), |s| s.clear_message_if(&text));
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
