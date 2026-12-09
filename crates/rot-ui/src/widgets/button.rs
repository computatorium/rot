use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::{baseline_origin, control_frame};

/// Push button: click, Space or Enter emits [`Event::Clicked`].
pub struct Button {
    label: String,
    cache: Option<TextLayout>,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            cache: None,
        }
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    /// Change the label; true if it changed.
    pub fn set_label(&mut self, l: impl Into<String>) -> bool {
        let l = l.into();
        if l == self.label {
            return false;
        }
        self.label = l;
        self.cache = None;
        true
    }

    fn text(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
    ) {
        if self.cache.as_ref().is_none_or(|l| l.scale() != scale) {
            self.cache = Some(ts.layout(&self.label, theme.text_style(look), None, scale));
        }
    }
}

impl Widget for Button {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.button);
        self.text(cx.text, cx.theme, &look, cx.scale);
        let tw = self.cache.as_ref().map_or(0.0, |l| l.width().ceil());
        let h = cx.theme.metrics.control_h;
        let m = Measured::from(((tw + 2.0 * look.pad_x).max(h * 2.0), h));
        match self.cache.as_ref() {
            Some(l) => m.with_baseline(super::centred_baseline(h, l)),
            None => m,
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.button);
        let pressed = cx.pressed && cx.hovered;
        let bg = if pressed {
            look.bg_pressed
        } else if cx.hovered {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        control_frame(cx, &look, cx.px, pressed);
        self.text(cx.text, cx.theme, &look, cx.scale);
        let Some(l) = self.cache.as_ref() else {
            return;
        };
        let tw = (l.width() * cx.scale).round() as i32;
        let pad = ((cx.px.w() - tw) / 2).max(0);
        let (x, mut y) = baseline_origin(cx.bounds, cx.px, pad, l, cx.scale);
        if pressed {
            y += cx.line(1.0) as f32;
        }
        let fg = look.fg;
        cx.painter.text(cx.text, l, x, y, fg);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerEnter | Input::PointerLeave | Input::Press { .. } => {
                cx.repaint();
                matches!(
                    ev,
                    Input::Press {
                        button: BUTTON_LEFT,
                        ..
                    }
                )
            }
            Input::Release {
                button: BUTTON_LEFT,
                inside,
                ..
            } => {
                cx.repaint();
                if *inside {
                    cx.emit(Event::Clicked(cx.id));
                }
                true
            }
            Input::Key(k)
                if matches!(k.key, Key::Space | Key::Enter) && !k.mods.ctrl && !k.mods.alt =>
            {
                cx.emit(Event::Clicked(cx.id));
                true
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
            role: Role::Button,
            label: Some(self.label.clone()),
            ..Access::default()
        }
    }
}
