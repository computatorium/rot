use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::{PxRect, px};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::checkbox::box_size;

/// On/off switch with a label: a sunken track with a raised square thumb;
/// "on" fills the track in the selection colour (inversion) and puts the
/// thumb right. Click or Space toggles and emits [`Event::Toggled`].
pub struct Switch {
    label: String,
    on: bool,
    cache: Option<TextLayout>,
}

impl Switch {
    pub fn new(label: impl Into<String>, on: bool) -> Switch {
        Switch {
            label: label.into(),
            on,
            cache: None,
        }
    }
    pub fn value(&self) -> bool {
        self.on
    }
    /// True if it changed.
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

/// Track size in logical px: twice as wide as high.
fn track_size(control_h: f32) -> (f32, f32) {
    let h = box_size(control_h);
    (h * 2.0, h)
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
        Measured::from((track_size(m.control_h).0 + look.pad_x + tw, m.control_h)).with_baseline(b)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.checkbox);
        let thumb_look = cx.look(&cx.theme.button);
        let s = cx.scale;
        let m = cx.theme.metrics;
        let (tw, th) = track_size(m.control_h);
        let (tw, th) = (px(tw, s), px(th, s));
        let y0 = cx.px.y0 + (cx.px.h() - th) / 2;
        let track = PxRect::new(cx.px.x0, y0, cx.px.x0 + tw, y0 + th);
        let bw = cx.line(m.bevel);
        cx.painter
            .bevel(track, bw, false, look.bevel_light, look.bevel_dark);
        let inner = track.inset(bw);
        let fill = if self.on {
            Some(look.selection)
        } else if cx.hovered {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(c) = fill {
            cx.painter.fill(inner, c);
        }
        // Square thumb as high as the inside of the track.
        let t = inner.h();
        let tx = if self.on { inner.x1 - t } else { inner.x0 };
        let thumb = PxRect::new(tx, inner.y0, tx + t, inner.y1);
        if let Some(bg) = thumb_look.bg {
            cx.painter.fill(thumb, bg);
        }
        cx.painter.bevel(
            thumb,
            bw,
            true,
            thumb_look.bevel_light,
            thumb_look.bevel_dark,
        );
        if cx.focused && cx.window_focused {
            cx.painter
                .frame(track.inset(bw), cx.line(m.border), look.focus);
        }
        self.text(cx.text, cx.theme, s);
        let Some(l) = self.cache.as_ref() else {
            return;
        };
        let (x, y) = super::baseline_origin(cx.bounds, cx.px, tw + px(look.pad_x, s), l, s);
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
