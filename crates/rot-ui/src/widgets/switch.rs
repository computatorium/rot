use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::{PxRect, px};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

pub struct Switch {
    label: String,
    on: bool,
    cache: Option<TextLayout>,
    track_fill: super::Glyph,
    track_edge: super::Glyph,
    thumb: super::Glyph,
}

fn pill(w: f32, h: f32, inset: f32) -> Option<tiny_skia::Path> {
    let (x, y) = (inset, inset);
    let (w, h) = (w - 2.0 * inset, h - 2.0 * inset);
    let r = h / 2.0;
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
}

fn disc(w: f32, h: f32) -> Option<tiny_skia::Path> {
    tiny_skia::PathBuilder::from_circle(w / 2.0, h / 2.0, w.min(h) / 2.0)
}

impl Switch {
    pub fn new(label: impl Into<String>, on: bool) -> Switch {
        Switch {
            label: label.into(),
            on,
            cache: None,
            track_fill: super::Glyph::default(),
            track_edge: super::Glyph::default(),
            thumb: super::Glyph::default(),
        }
    }
    pub fn value(&self) -> bool {
        self.on
    }

    pub fn set_value(&mut self, on: bool) -> bool {
        let changed = self.on != on;
        self.on = on;
        changed
    }

    fn text(&mut self, ts: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.cache.as_ref().is_none_or(|l| l.scale() != scale) {
            let st = theme.text_style(&theme.label);
            self.cache = Some(ts.layout(&self.label, st, None, scale));
        }
    }

    fn toggle(&mut self, cx: &mut Cx<'_>) {
        self.on = !self.on;
        cx.emit(Event::Toggled(cx.id, self.on));
        cx.repaint();
    }
}

fn track_size(height: f32) -> (f32, f32) {
    (height * 2.0, height)
}

impl Widget for Switch {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.text(cx.text, cx.theme, cx.scale);
        let look = cx.look(&cx.theme.checkbox);
        let tw = self.cache.as_ref().map_or(0.0, |l| l.width().ceil());
        let m = &cx.theme.metrics;
        let b = match self.cache.as_ref() {
            Some(l) => super::centred_baseline(m.control_h, l),
            None => 0.0,
        };
        Measured::from((track_size(m.switch_h).0 + look.pad_x + tw, m.control_h)).with_baseline(b)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.checkbox);
        let s = cx.scale;
        let m = cx.theme.metrics;
        let (tw, th) = track_size(m.switch_h);
        let (tw, th) = (px(tw, s), px(th, s));
        let y0 = cx.px.y0 + (cx.px.h() - th) / 2;
        let track = PxRect::new(cx.px.x0, y0, cx.px.x0 + tw, y0 + th);
        let bw = cx.line(m.border);
        let sw = (bw as f32).max(1.0);
        let (fill, edge, knob) = if self.on {
            (look.inverse, look.inverse, look.inverse_text)
        } else {
            let base = if cx.hovered { look.bg_hover } else { look.bg };
            (
                base.unwrap_or(look.bg_pressed.unwrap_or(look.border)),
                look.muted,
                look.muted,
            )
        };
        self.track_fill
            .draw(cx.painter, track, fill, None, |w, h| pill(w, h, 0.0));
        let edge = if cx.focused && cx.window_focused && self.label.is_empty() {
            look.focus
        } else {
            edge
        };
        self.track_edge
            .draw(cx.painter, track, edge, Some(sw), |w, h| {
                pill(w, h, sw / 2.0)
            });
        let pad = (th / 5).max(bw + 1);
        let inner = track.inset(pad);
        let t = inner.h();
        let tx = if self.on { inner.x1 - t } else { inner.x0 };
        let thumb = PxRect::new(tx, inner.y0, tx + t, inner.y1);
        self.thumb.draw(cx.painter, thumb, knob, None, disc);
        self.text(cx.text, cx.theme, s);
        let Some(l) = self.cache.as_ref() else {
            return;
        };
        let (x, y) = super::text_origin(cx.px, tw + px(look.pad_x, s), l);
        let row = cx.px;
        super::focus_label(cx, &look, row, x, l);
        cx.painter.text(cx.text, l, x, y, look.fg);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerEnter | Input::PointerLeave => {
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Release {
                button: BUTTON_LEFT,
                inside,
                ..
            } => {
                if *inside {
                    self.toggle(cx);
                }
                true
            }
            Input::Key(k) if k.key == Key::Space && !k.mods.ctrl && !k.mods.alt => {
                self.toggle(cx);
                true
            }
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn invalidate(&mut self) {
        self.cache = None;
        self.track_fill.clear();
        self.track_edge.clear();
        self.thumb.clear();
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Switch,
            label: Some(self.label.clone()),
            toggled: Some(self.on),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Bool(self.on))
    }
}
