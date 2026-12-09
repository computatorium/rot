use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::PxRect;
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

/// Check box with a label: click or Space toggles and emits
/// [`Event::Toggled`].
pub struct Checkbox {
    label: String,
    checked: bool,
    cache: Option<TextLayout>,
    /// The check mark rasterized for the current box size and colour.
    mark: Option<(PxRect, rot_theme::Rgba, f32, crate::Image)>,
}

impl Checkbox {
    pub fn new(label: impl Into<String>, checked: bool) -> Checkbox {
        Checkbox {
            label: label.into(),
            checked,
            cache: None,
            mark: None,
        }
    }
    pub fn value(&self) -> bool {
        self.checked
    }
    /// True if it changed.
    pub fn set_value(&mut self, c: bool) -> bool {
        let changed = self.checked != c;
        self.checked = c;
        changed
    }

    fn text(&mut self, ts: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.cache.as_ref().is_none_or(|l| l.scale() != scale) {
            let st = theme.text_style(&theme.label);
            self.cache = Some(ts.layout(&self.label, st, None, scale));
        }
    }

    fn toggle(&mut self, cx: &mut Cx<'_>) {
        self.checked = !self.checked;
        cx.emit(Event::Toggled(cx.id, self.checked));
        cx.repaint();
    }
}

/// Box edge length in logical px for a control height.
pub(super) fn box_size(control_h: f32) -> f32 {
    (control_h * 0.55).round()
}

impl Widget for Checkbox {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.text(cx.text, cx.theme, cx.scale);
        let look = cx.look(&cx.theme.checkbox);
        let tw = self.cache.as_ref().map_or(0.0, |l| l.width().ceil());
        let m = &cx.theme.metrics;
        let b = match self.cache.as_ref() {
            Some(l) => super::centred_baseline(m.control_h, l),
            None => 0.0,
        };
        Measured::from((box_size(m.control_h) + look.pad_x + tw, m.control_h)).with_baseline(b)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.checkbox);
        let m = cx.theme.metrics;
        let bs = crate::geom::px(box_size(m.control_h), cx.scale);
        let y0 = cx.px.y0 + (cx.px.h() - bs) / 2;
        let bx = PxRect::new(cx.px.x0, y0, cx.px.x0 + bs, y0 + bs);
        let bg = if cx.hovered { look.bg_hover } else { look.bg };
        if let Some(bg) = bg {
            cx.painter.fill(bx, bg);
        }
        let inner = super::control_frame(cx, &look, bx, false);
        if self.checked {
            let sw = (cx.scale * 1.6).max(1.5);
            let size = PxRect::new(0, 0, inner.w(), inner.h());
            let fresh = matches!(&self.mark, Some((s, c, w, _))
                if *s == size && *c == look.fg && *w == sw);
            if !fresh {
                let (w, h) = (inner.w() as f32, inner.h() as f32);
                let mut pb = tiny_skia::PathBuilder::new();
                pb.move_to(w * 0.2, h * 0.52);
                pb.line_to(w * 0.42, h * 0.74);
                pb.line_to(w * 0.8, h * 0.28);
                self.mark = pb
                    .finish()
                    .and_then(|path| {
                        crate::render_path(
                            inner.w() as u32,
                            inner.h() as u32,
                            &path,
                            look.fg,
                            Some(sw),
                        )
                    })
                    .map(|img| (size, look.fg, sw, img));
            }
            if let Some((_, _, _, img)) = &self.mark {
                cx.painter.image(img, inner, None);
            }
        }
        self.text(cx.text, cx.theme, cx.scale);
        let Some(l) = self.cache.as_ref() else {
            return;
        };
        let pad = bs + crate::geom::px(look.pad_x, cx.scale);
        let (x, y) = super::baseline_origin(cx.bounds, cx.px, pad, l, cx.scale);
        // The focus ring is drawn around the box (control_frame), the
        // label stays plain.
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
            role: Role::CheckBox,
            label: Some(self.label.clone()),
            toggled: Some(self.checked),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Bool(self.checked))
    }
}
