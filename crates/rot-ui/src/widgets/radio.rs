use crate::widget::{Avail, Constraint, MeasureCx, Measured};
use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

use super::text_origin;

pub struct RadioGroup {
    options: Vec<String>,
    selected: usize,
    horizontal: bool,
    hover: Option<usize>,
    text: Vec<TextLayout>,
    text_scale: f32,

    rects: Vec<Bounds>,
    disc: super::Glyph,
    ring: super::Glyph,
    dot: super::Glyph,
}

fn circle(w: f32, h: f32, inset: f32) -> Option<tiny_skia::Path> {
    tiny_skia::PathBuilder::from_circle(w / 2.0, h / 2.0, (w.min(h) / 2.0 - inset).max(0.0))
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
            disc: super::Glyph::default(),
            ring: super::Glyph::default(),
            dot: super::Glyph::default(),
        }
    }

    pub fn horizontal(mut self, h: bool) -> Self {
        self.horizontal = h;
        self
    }

    pub fn value(&self) -> usize {
        self.selected
    }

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

    fn arrange(&mut self, m: &crate::Metrics, pad_x: f32, limit: Option<f32>) -> (f32, f32) {
        let widths: Vec<f32> = self
            .text
            .iter()
            .map(|t| m.mark + pad_x + t.width().ceil())
            .collect();
        let row = widths.iter().sum::<f32>() + m.lg * widths.len().saturating_sub(1) as f32;
        let across = self.horizontal && limit.is_none_or(|l| row <= l);
        self.rects.clear();
        let (mut x, mut y) = (0.0f32, 0.0f32);
        let (mut w, mut h) = (0.0f32, 0.0f32);
        for rw in widths {
            if across {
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
        (w, h)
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
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        self.ensure_text(cx.text, cx.theme, cx.scale);
        let m = cx.theme.metrics;
        let look = cx.look(&cx.theme.checkbox);
        let limit = match c.width {
            Avail::MinContent => Some(0.0),
            other => other.limit(),
        };
        let (w, h) = self.arrange(&m, look.pad_x, limit);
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
        self.arrange(&m, look.pad_x, Some(cx.bounds.w()));
        let bs = px(m.mark, s);
        let bw = cx.line(m.border);
        let ring = cx.focused && cx.window_focused;
        for (i, (r, l)) in self.rects.iter().zip(&self.text).enumerate() {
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
                self.disc
                    .draw(cx.painter, bx, bg, None, |w, h| circle(w, h, 0.0));
            }
            let chosen = i == self.selected;
            let edge = if ring && chosen { look.focus } else { look.fg };
            let sw = (bw as f32).max(1.0);
            self.ring.draw(cx.painter, bx, edge, Some(sw), |w, h| {
                circle(w, h, sw / 2.0)
            });
            if chosen {
                let q = (bs / 4).max(1);
                self.dot
                    .draw(cx.painter, bx.inset(q), look.fg, None, |w, h| {
                        circle(w, h, 0.0)
                    });
            }
            let (x, y) = text_origin(rb, rp, bs + px(look.pad_x, s), l, s);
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
        self.disc.clear();
        self.ring.clear();
        self.dot.clear();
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
