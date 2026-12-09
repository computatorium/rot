use rot_text::TextLayout;

use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::{control_frame, text_origin};

/// Push button: click, Space or Enter emits [`Event::Clicked`].
pub struct Button {
    label: String,
    disabled: bool,
    cache: Option<TextLayout>,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            disabled: false,
            cache: None,
        }
    }
    pub fn label(&self) -> &str {
        &self.label
    }
    pub fn set_label(&mut self, l: impl Into<String>) {
        self.label = l.into();
        self.cache = None;
    }
    pub fn set_disabled(&mut self, d: bool) {
        self.disabled = d;
    }

    fn text(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
    ) {
        if self.cache.as_ref().is_none_or(|l| l.scale() != scale) {
            self.cache = Some(ts.layout(&self.label, &theme.text_style(look), None, scale));
        }
    }
}

impl Widget for Button {
    fn measure(&mut self, cx: &mut Cx<'_>, _max_w: Option<f32>) -> (f32, f32) {
        let look = cx.look(&cx.theme.button);
        self.text(cx.text, cx.theme, &look, cx.scale);
        let tw = self.cache.as_ref().map_or(0.0, |l| l.width().ceil());
        let h = cx.theme.metrics.control_h;
        ((tw + 2.0 * look.pad_x).max(h * 2.0), h)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.button);
        let pressed = cx.pressed && cx.hovered;
        let bg = if pressed {
            look.bg_pressed
        } else if cx.hovered && !self.disabled {
            look.bg_hover
        } else {
            look.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(cx.px, bg);
        }
        control_frame(cx, &look, cx.px, pressed);
        self.text(cx.text, cx.theme, &look, cx.scale);
        let l = self.cache.as_ref().expect("laid out");
        let tw = (l.width() * cx.scale).round() as i32;
        let pad = ((cx.px.w() - tw) / 2).max(0);
        let (x, mut y) = text_origin(cx.px, pad, l, cx.scale);
        if pressed {
            y += cx.line(1.0) as f32;
        }
        let fg = if self.disabled { look.muted } else { look.fg };
        cx.painter.text(cx.text, l, x, y, fg);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if self.disabled {
            return false;
        }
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
        !self.disabled
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::Button,
            label: Some(self.label.clone()),
            disabled: self.disabled,
            ..Access::default()
        }
    }
}
