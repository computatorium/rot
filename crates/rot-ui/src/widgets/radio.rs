use crate::widget::{Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::checkbox::box_size;
use super::{baseline_origin, control_frame_ring};

/// A group of mutually exclusive options drawn as a column (or row) of
/// sunken boxes, the chosen one filled. One tab stop: arrows move the
/// choice, Space chooses; emits [`Event::SelectionChanged`].
pub struct RadioGroup {
    options: Vec<String>,
    selected: usize,
    horizontal: bool,
    hover: Option<usize>,
    text: Vec<TextLayout>,
    text_scale: f32,
    /// Option rectangles, logical, relative to the widget.
    rects: Vec<Bounds>,
}

impl RadioGroup {
    pub fn new<S: Into<String>>(options: impl IntoIterator<Item = S>, selected: usize) -> Self {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        let selected = selected.min(options.len().saturating_sub(1));
        RadioGroup {
            options,
            selected,
            horizontal: false,
            hover: None,
            text: Vec::new(),
            text_scale: 0.0,
            rects: Vec::new(),
        }
    }

    pub fn horizontal(mut self, h: bool) -> Self {
        self.horizontal = h;
        self
    }

    pub fn value(&self) -> usize {
        self.selected
    }

    /// True if it changed.
    pub fn set_value(&mut self, i: usize) -> bool {
        let i = i.min(self.options.len().saturating_sub(1));
        let changed = self.selected != i;
        self.selected = i;
        changed
    }

    fn ensure_text(&mut self, ts: &mut rot_text::TextSystem, theme: &crate::Theme, scale: f32) {
        if self.text_scale == scale && self.text.len() == self.options.len() {
            return;
        }
        let st = theme.text_style(&theme.label);
        self.text = self
            .options
            .iter()
            .map(|o| ts.layout(o, st, None, scale))
            .collect();
        self.text_scale = scale;
    }

    fn at(&self, x: f32, y: f32, b: Bounds) -> Option<usize> {
        self.rects
            .iter()
            .position(|r| r.translate(b.x0, b.y0).contains(x, y))
    }

    fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        if i < self.options.len() && i != self.selected {
            self.selected = i;
            cx.emit(Event::SelectionChanged(cx.id, i));
        }
        cx.repaint();
    }
}

impl Widget for RadioGroup {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.ensure_text(cx.text, cx.theme, cx.scale);
        let m = cx.theme.metrics;
        let look = cx.look(&cx.theme.checkbox);
        let bs = box_size(m.control_h);
        self.rects.clear();
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let (mut w, mut h) = (0.0f32, 0.0f32);
        for t in &self.text {
            let rw = bs + look.pad_x + t.width().ceil();
            if self.horizontal {
                self.rects.push(Bounds::new(x, 0.0, x + rw, m.control_h));
                x += rw + m.lg;
                w = x - m.lg;
                h = m.control_h;
            } else {
                self.rects.push(Bounds::new(0.0, y, rw, y + m.control_h));
                y += m.control_h;
                w = w.max(rw);
                h = y;
            }
        }
        let m = Measured::from((w, h));
        match self.text.first() {
            Some(l) => m.with_baseline(super::centred_baseline(cx.theme.metrics.control_h, l)),
            None => m,
        }
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.checkbox);
        let s = cx.scale;
        self.ensure_text(cx.text, cx.theme, s);
        let m = cx.theme.metrics;
        let bs = px(box_size(m.control_h), s);
        let bw = cx.line(m.bevel);
        let ring = cx.focused && cx.window_focused;
        for (i, r) in self.rects.iter().enumerate() {
            let rb = r.translate(cx.bounds.x0, cx.bounds.y0);
            let rp = snap(rb, s);
            let y0 = rp.y0 + (rp.h() - bs) / 2;
            let bx = PxRect::new(rp.x0, y0, rp.x0 + bs, y0 + bs);
            let bg = if self.hover == Some(i) {
                look.bg_hover
            } else {
                look.bg
            };
            if let Some(bg) = bg {
                cx.painter.fill(bx, bg);
            }
            let chosen = i == self.selected;
            control_frame_ring(cx, &look, bx, false, ring && chosen);
            if chosen {
                let inner = bx.inset(bw);
                let q = (inner.w() / 4).max(1);
                cx.painter.fill(inner.inset(q), look.fg);
            }
            let l = &self.text[i];
            let (x, y) = baseline_origin(rb, rp, bs + px(look.pad_x, s), l, s);
            cx.painter.text(cx.text, l, x, y, look.fg);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::PointerMove { x, y } => {
                let h = self.at(*x, *y, cx.bounds);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                self.hover = None;
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                if let Some(i) = self.at(*x, *y, cx.bounds) {
                    self.choose(cx, i);
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Key(k) if !k.mods.ctrl && !k.mods.alt => {
                let n = self.options.len();
                if n == 0 {
                    return false;
                }
                let t = match k.key {
                    Key::Up | Key::Left => self.selected.saturating_sub(1),
                    Key::Down | Key::Right => (self.selected + 1).min(n - 1),
                    Key::Home => 0,
                    Key::End => n - 1,
                    _ => return false,
                };
                self.choose(cx, t);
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
        !self.options.is_empty()
    }

    fn invalidate(&mut self) {
        self.text.clear();
        self.text_scale = 0.0;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::RadioButton,
            label: self.options.get(self.selected).cloned(),
            items: self
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| (o.clone(), i == self.selected, Bounds::default()))
                .collect(),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Index(Some(self.selected)))
    }
}
