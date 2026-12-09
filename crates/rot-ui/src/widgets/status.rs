use crate::FrameTime;
use crate::widget::{Constraint, MeasureCx, Measured};

use crate::geom::{Bounds, PxRect, px};
use crate::theme::Tone;
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, PaintCx, Role, Widget};

use super::progress::{Sweep, paint_bar};
use super::{TextCache, control_frame_ring, text_origin};

/// Work in progress shown in a [`StatusBar`].
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressState {
    pub label: String,
    /// Done fraction; `None` = indeterminate.
    pub fraction: Option<f32>,
    /// Show a Cancel button.
    pub cancellable: bool,
}

impl ProgressState {
    /// Cancellable progress.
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

/// The bottom bar of a window: a transient message on the left (with a
/// [`Tone`]), permanent fields on the right (in the order first set,
/// separated by lines) and, left of them, a progress slot (label, bar and
/// a Cancel button). Clicking Cancel emits [`Event::Clicked`] with the
/// status bar's id — the only event it emits. One widget paints all parts.
/// Indeterminate progress animates itself on the frame clock while the
/// surface is visible (the shared `Sweep` of the progress bar).
pub struct StatusBar {
    message: Option<(String, Tone)>,
    fields: Vec<(String, String)>,
    progress: Option<ProgressState>,
    sweep: Sweep,
    msg_l: TextCache,
    field_l: Vec<TextCache>,
    prog_l: TextCache,
    cancel_l: TextCache,
    /// The Cancel button from the last paint (physical px).
    cancel: Option<PxRect>,
    cancel_b: Option<Bounds>,
    cancel_hover: bool,
    cancel_pressed: bool,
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
            msg_l: TextCache::default(),
            field_l: Vec::new(),
            prog_l: TextCache::default(),
            cancel_l: TextCache::default(),
            cancel: None,
            cancel_b: None,
            cancel_hover: false,
            cancel_pressed: false,
        }
    }
    pub fn message(&self) -> Option<(&str, Tone)> {
        self.message.as_ref().map(|(t, tone)| (t.as_str(), *tone))
    }
    /// Show a message; true if it changed.
    pub fn set_message(&mut self, text: impl Into<String>, tone: Tone) -> bool {
        let m = Some((text.into(), tone));
        let changed = m != self.message;
        self.message = m;
        changed
    }
    pub fn clear_message(&mut self) -> bool {
        self.message.take().is_some()
    }
    /// Clear the message only if it is still `text` (a timeout for a
    /// message that a newer one may have replaced).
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
    /// Set a permanent field (new keys go to the right end); empty text
    /// removes it. True if anything changed.
    pub fn set_field(&mut self, key: &str, text: impl Into<String>) -> bool {
        let text = text.into();
        let at = self.fields.iter().position(|(k, _)| k == key);
        match (at, text.is_empty()) {
            (Some(i), true) => {
                self.fields.remove(i);
                self.field_l.remove(i);
                true
            }
            (Some(i), false) if self.fields[i].1 != text => {
                self.fields[i].1 = text;
                true
            }
            (None, false) => {
                self.fields.push((key.to_string(), text));
                self.field_l.push(TextCache::default());
                true
            }
            _ => false,
        }
    }
    pub fn progress(&self) -> Option<&ProgressState> {
        self.progress.as_ref()
    }
    /// Show (or with `None` hide) the progress slot; true if it changed.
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
        // Right to left: fields (last set at the right end), then progress.
        let mut x = row.x1 - pad;
        for i in (0..self.fields.len()).rev() {
            let l = self.field_l[i].get(cx.text, cx.theme, &look, &self.fields[i].1, s);
            let w = crate::geom::px(l.width(), s);
            let (_, y) = text_origin(row, 0, l, s);
            cx.painter.text(cx.text, l, (x - w) as f32, y, look.fg);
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
                let l = self.cancel_l.get(cx.text, cx.theme, &blook, CANCEL, s);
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
                let l = self.cancel_l.get(cx.text, cx.theme, &blook, CANCEL, s);
                let tw = crate::geom::px(l.width(), s);
                let (tx, ty) = text_origin(r, (r.w() - tw) / 2, l, s);
                cx.painter.text(cx.text, l, tx, ty, blook.fg);
                self.cancel = Some(r);
                let f = |v: i32| v as f32 / s;
                self.cancel_b = Some(Bounds::new(f(r.x0), f(r.y0), f(r.x1), f(r.y1)));
                x = r.x0 - sm;
            }
            let bw = px(m.control_h * 5.0, s);
            let bh = px((m.control_h * 0.6).round(), s).min(row.h());
            let by = row.y0 + (row.h() - bh) / 2;
            let bar = PxRect::new(x - bw, by, x, by + bh);
            paint_bar(cx, &mlook, bar, pr.fraction, self.sweep.phase(), None);
            x = bar.x0 - sm;
            if !pr.label.is_empty() {
                let l = self.prog_l.get(cx.text, cx.theme, &look, &pr.label, s);
                let w = crate::geom::px(l.width(), s);
                let (_, y) = text_origin(row, 0, l, s);
                cx.painter.text(cx.text, l, (x - w) as f32, y, look.fg);
                x -= w + sm;
            }
        }
        if let Some((text, tone)) = &self.message {
            let c = cx.tone(&look, *tone);
            let clip = cx.painter.clip();
            let room = PxRect::new(row.x0 + pad, row.y0, x.max(row.x0 + pad), row.y1);
            cx.painter.set_clip(clip.intersect(&room));
            let l = self.msg_l.get(cx.text, cx.theme, &look, text, s);
            let (tx, ty) = text_origin(row, pad, l, s);
            cx.painter.text(cx.text, l, tx, ty, c);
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

    fn invalidate(&mut self) {
        self.msg_l.clear();
        self.prog_l.clear();
        self.cancel_l.clear();
        for f in &mut self.field_l {
            f.clear();
        }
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
        // The Cancel button (bounds from the last paint, logical).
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
