use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::{PxRect, px};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::{control_frame, text_origin};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonStyle {
    #[default]
    Standard,

    Compact,

    Primary,

    Destructive,
}

pub struct Button {
    label: String,
    style: ButtonStyle,
    icon: Option<String>,
    tooltip: Option<String>,
    bounds: crate::Bounds,
    cache: Option<TextLayout>,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Button {
        Button {
            label: label.into(),
            style: ButtonStyle::Standard,
            icon: None,
            tooltip: None,
            bounds: crate::Bounds::default(),
            cache: None,
        }
    }

    pub fn icon(name: impl Into<String>) -> Button {
        let mut b = Button::new("");
        b.icon = Some(name.into());
        b
    }

    pub fn caption(mut self, label: impl Into<String>) -> Button {
        self.label = label.into();
        self
    }

    pub fn tooltip(mut self, text: impl Into<String>) -> Button {
        self.tooltip = Some(text.into());
        self
    }

    pub fn set_tooltip(&mut self, text: Option<String>) {
        self.tooltip = text;
    }

    pub fn set_icon(&mut self, name: &str) -> bool {
        if self.icon.as_deref() == Some(name) {
            return false;
        }
        self.icon = Some(name.to_string());
        true
    }

    pub fn style(mut self, style: ButtonStyle) -> Button {
        self.style = style;
        self
    }

    fn family<'a>(&self, theme: &'a crate::Theme) -> &'a crate::Look {
        match self.style {
            ButtonStyle::Standard | ButtonStyle::Primary | ButtonStyle::Destructive => {
                &theme.button
            }
            ButtonStyle::Compact => &theme.toolbar,
        }
    }

    fn look(&self, cx: &crate::PaintCx<'_, '_>) -> crate::Look {
        let mut look = cx.look(self.family(cx.theme));
        if self.style == ButtonStyle::Primary && !cx.disabled {
            let (on, accent) = (look.inverse_text, look.inverse);
            look.bg = Some(accent);
            look.bg_hover = Some(accent.mix(&on, crate::theme::HOVER_MIX));
            look.bg_pressed = Some(accent.mix(&look.fg, crate::theme::HOVER_MIX));
            look.fg = on;
        }
        if self.style == ButtonStyle::Destructive && !cx.disabled {
            let c = &cx.theme.tokens.colors;
            look.bg = Some(c.urgent);
            look.bg_hover = Some(c.urgent.mix(&c.urgent_text, crate::theme::HOVER_MIX));
            look.bg_pressed = Some(c.urgent.mix(&look.fg, crate::theme::HOVER_MIX));
            look.fg = c.urgent_text;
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

    fn icon_extent(&self, theme: &crate::Theme) -> (f32, f32) {
        match self.icon {
            Some(_) => (theme.metrics.row_icon(), theme.metrics.sm),
            None => (0.0, 0.0),
        }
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
        let (iw, gap) = self.icon_extent(cx.theme);
        let tw = tw + iw + if self.label.is_empty() { 0.0 } else { gap };
        let min = match (self.style, self.icon.is_some() && self.label.is_empty()) {
            (_, true) => h,
            (ButtonStyle::Standard | ButtonStyle::Primary | ButtonStyle::Destructive, false) => {
                h * 2.0
            }
            (ButtonStyle::Compact, false) => 0.0,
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
        self.bounds = cx.bounds;
        self.text(cx.text, cx.theme, &look, cx.scale);
        let (iw, gap) = self.icon_extent(cx.theme);
        let has_text = !self.label.is_empty();
        let tw = self.cache.as_ref().map_or(0, |l| px(l.width(), cx.scale));
        let (iwp, gapp) = (px(iw, cx.scale), px(gap, cx.scale));
        let total = tw + iwp + if has_text { gapp } else { 0 };
        let pad = ((cx.px.w() - total) / 2).max(0);
        let nudge = if pressed { cx.line(1.0) } else { 0 };
        if let Some(name) = self.icon.clone() {
            let x0 = cx.px.x0 + pad;
            let area = PxRect::new(x0, cx.px.y0 + nudge, x0 + iwp, cx.px.y1 + nudge);
            super::paint_icon(cx, Some(&name), None, iw, area, look.fg);
        }
        if has_text && let Some(l) = self.cache.as_ref() {
            let lead = pad + iwp + if iwp > 0 { gapp } else { 0 };
            let (x, y) = text_origin(cx.px, lead, l);
            cx.painter.text(cx.text, l, x, y + nudge as f32, look.fg);
        }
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

    fn is_default(&self) -> bool {
        self.style == ButtonStyle::Primary
    }

    fn invalidate(&mut self) {
        self.cache = None;
    }

    fn tooltip(&self) -> Option<(String, crate::Bounds)> {
        Some((self.tooltip.clone()?, self.bounds))
    }

    fn access(&self) -> Access {
        let label = if self.label.is_empty() {
            self.tooltip.clone().unwrap_or_default()
        } else {
            self.label.clone()
        };
        Access {
            role: Role::Button,
            label: Some(label),
            ..Access::default()
        }
    }
}
