use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::{control_frame, text_origin};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonStyle {
    #[default]
    Standard,

    Compact,

    Primary,
}

pub struct Button {
    label: String,
    style: ButtonStyle,
    cache: Option<TextLayout>,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            style: ButtonStyle::Standard,
            cache: None,
        }
    }
    pub fn style(mut self, style: ButtonStyle) -> Button {
        self.style = style;
        self
    }

    fn family<'a>(&self, theme: &'a crate::Theme) -> &'a crate::Look {
        match self.style {
            ButtonStyle::Standard | ButtonStyle::Primary => &theme.button,
            ButtonStyle::Compact => &theme.toolbar,
        }
    }

    fn look(&self, cx: &crate::PaintCx<'_, '_>) -> crate::Look {
        let mut look = cx.look(self.family(cx.theme));
        if self.style == ButtonStyle::Primary && !cx.disabled {
            let (on, accent) = (look.selection_text, look.selection);
            look.bg = Some(accent);
            look.bg_hover = Some(accent.mix(&on, crate::theme::HOVER_MIX));
            look.bg_pressed = Some(accent.mix(&look.fg, crate::theme::HOVER_MIX));
            look.fg = on;
        }
        look
    }
    pub fn set_style(&mut self, style: ButtonStyle) -> bool {
        let changed = self.style != style;
        self.style = style;
        changed
    }

    pub fn label(&self) -> &str {
        &self.label
    }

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
        let look = cx.look(self.family(cx.theme));
        self.text(cx.text, cx.theme, &look, cx.scale);
        let tw = self.cache.as_ref().map_or(0.0, |l| l.width().ceil());
        let h = cx.theme.metrics.control_h;
        let min = match self.style {
            ButtonStyle::Standard | ButtonStyle::Primary => h * 2.0,
            ButtonStyle::Compact => 0.0,
        };
        let m = Measured::from(((tw + 2.0 * look.pad_x).max(min), h));
        match self.cache.as_ref() {
            Some(l) => m.with_baseline(super::centred_baseline(h, l)),
            None => m,
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let mut look = self.look(cx);
        let pressed = cx.pressed && cx.hovered;
        if self.style == ButtonStyle::Compact && !pressed {
            look.edge = crate::theme::Edge::Flat;
        }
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
        let tw = crate::geom::px(l.width(), cx.scale);
        let pad = ((cx.px.w() - tw) / 2).max(0);
        let (x, mut y) = text_origin(cx.bounds, cx.px, pad, l, cx.scale);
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
