use rot_text::TextSystem;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::popup::{PopupResult, PopupSpec};
use crate::theme::HOVER_MIX;
use crate::widget::{
    Access, BUTTON_LEFT, Constraint, CursorShape, Cx, Event, ImeState, Input, Key, MeasureCx,
    Measured, PaintCx, Role, Widget,
};

use super::combo::ComboList;
use super::{TextInput, filter_items};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Chip(usize),
    Close(usize),
    Entry,
}

struct Flow {
    chips: Vec<Bounds>,
    entry: Bounds,
    height: f32,
}

pub struct TagInput {
    tags: Vec<String>,
    suggestions: Vec<String>,
    shown: Vec<String>,
    input: TextInput,
    hover: Option<Hit>,
    cross: super::Glyph,
}

impl Default for TagInput {
    fn default() -> Self {
        TagInput::new()
    }
}

impl TagInput {
    pub fn new() -> TagInput {
        let mut input = TextInput::new();
        input.bare = true;
        TagInput {
            tags: Vec::new(),
            suggestions: Vec::new(),
            shown: Vec::new(),
            input,
            hover: None,
            cross: super::Glyph::default(),
        }
    }

    pub fn placeholder(mut self, p: impl Into<String>) -> TagInput {
        self.input = self.input.placeholder(p);
        self
    }

    pub fn value(&self) -> &[String] {
        &self.tags
    }

    pub fn set_value(&mut self, tags: Vec<String>) -> bool {
        let mut clean: Vec<String> = Vec::new();
        for t in tags {
            let t = t.trim().to_string();
            if !t.is_empty() && !clean.iter().any(|c| c.eq_ignore_ascii_case(&t)) {
                clean.push(t);
            }
        }
        if clean == self.tags {
            return false;
        }
        self.tags = clean;
        true
    }

    pub fn set_suggestions(&mut self, suggestions: Vec<String>) {
        self.suggestions = suggestions;
    }

    pub fn pending(&self) -> &str {
        self.input.value()
    }

    fn candidates(&self) -> Vec<String> {
        self.suggestions
            .iter()
            .filter(|s| !self.tags.iter().any(|t| t.eq_ignore_ascii_case(s)))
            .cloned()
            .collect()
    }

    fn widths(
        &self,
        ts: &mut TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
    ) -> Vec<f32> {
        let m = theme.metrics;
        self.tags
            .iter()
            .map(|t| {
                let w = ts
                    .layout_cached(t, theme.text_style(look), None, scale)
                    .width()
                    .ceil();
                m.sm + w + m.chip_h
            })
            .collect()
    }

    fn flow(widths: &[f32], m: &crate::theme::Metrics, width: f32) -> Flow {
        let (inset, gap, chip_h) = (m.sm, m.xs, m.chip_h);
        let vpad = ((m.control_h - chip_h) / 2.0).max(0.0);
        let right = (width - inset).max(inset);
        let (mut x, mut y) = (inset, vpad);
        let mut chips = Vec::with_capacity(widths.len());
        for w in widths {
            if x > inset && x + w > right {
                x = inset;
                y += chip_h + gap;
            }
            chips.push(Bounds::new(x, y, x + w, y + chip_h));
            x += w + gap;
        }
        let min = m.control_h * 4.0;
        if x > inset && right - x < min {
            x = inset;
            y += chip_h + gap;
        }
        Flow {
            chips,
            entry: Bounds::new(x, y, right.max(x + 1.0), y + chip_h),
            height: (y + chip_h + vpad).max(m.control_h),
        }
    }

    fn at(rel: Bounds, origin: Bounds) -> Bounds {
        Bounds::new(
            origin.x0 + rel.x0,
            origin.y0 + rel.y0,
            origin.x0 + rel.x1,
            origin.y0 + rel.y1,
        )
    }

    fn close_box(chip: Bounds) -> Bounds {
        Bounds::new((chip.x1 - chip.h()).max(chip.x0), chip.y0, chip.x1, chip.y1)
    }

    fn hit(&self, flow: &Flow, origin: Bounds, x: f32, y: f32) -> Option<Hit> {
        for (i, c) in flow.chips.iter().enumerate() {
            let c = Self::at(*c, origin);
            if c.contains(x, y) {
                return Some(if Self::close_box(c).contains(x, y) {
                    Hit::Close(i)
                } else {
                    Hit::Chip(i)
                });
            }
        }
        Self::at(flow.entry, origin)
            .contains(x, y)
            .then_some(Hit::Entry)
    }

    fn add(&mut self, cx: &mut Cx<'_>, text: &str) -> bool {
        let t = text.trim();
        if t.is_empty() {
            return false;
        }
        self.input.set_value("");
        cx.repaint();
        if self.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
            return true;
        }
        self.tags.push(t.to_string());
        cx.emit(Event::Changed(cx.id));
        cx.relayout();
        true
    }

    fn remove(&mut self, cx: &mut Cx<'_>, i: usize) {
        if i < self.tags.len() {
            self.tags.remove(i);
            self.hover = None;
            cx.emit(Event::Changed(cx.id));
            cx.relayout();
            cx.repaint();
        }
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        let pool = self.candidates();
        self.shown = filter_items(&pool, self.input.value())
            .into_iter()
            .filter_map(|i| pool.get(i).cloned())
            .collect();
        if self.shown.is_empty() {
            return;
        }
        let mut spec = PopupSpec::below(cx.bounds, ComboList::boxed(self.shown.clone(), None));
        spec.min_width = cx.bounds.w();
        cx.open_popup(spec);
    }

    fn complete(&mut self, cx: &mut Cx<'_>) -> bool {
        let text = self.input.value().to_string();
        if text.trim().is_empty() {
            return false;
        }
        let pool = self.candidates();
        let first = filter_items(&pool, &text)
            .into_iter()
            .filter_map(|i| pool.get(i))
            .find(|s| !s.eq_ignore_ascii_case(&text));
        match first {
            Some(s) => {
                let s = s.clone();
                self.input.set_value(s);
                cx.repaint();
                true
            }
            None => false,
        }
    }

    fn forward(&mut self, cx: &mut Cx<'_>, flow: &Flow, ev: &Input) -> bool {
        let entry = Self::at(flow.entry, cx.bounds);
        let (used, _) = cx.part(entry, cx.focused, false, |c| self.input.input(c, ev));
        used
    }

    fn current_flow(&self, cx: &mut Cx<'_>) -> Flow {
        let look = cx.look(&cx.theme.input);
        let widths = self.widths(cx.text, cx.theme, &look, cx.scale);
        Self::flow(&widths, &cx.theme.metrics, cx.bounds.w())
    }
}

impl Widget for TagInput {
    fn form_value(&self) -> Option<crate::dialog::Value> {
        let mut all = self.tags.clone();
        let pending = self.input.value().trim();
        if !pending.is_empty() && !all.iter().any(|t| t.eq_ignore_ascii_case(pending)) {
            all.push(pending.to_owned());
        }
        Some(crate::dialog::Value::List(all))
    }

    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.input);
        let m = cx.theme.metrics;
        let widths = self.widths(cx.text, cx.theme, &look, cx.scale);
        let total: f32 = widths.iter().sum::<f32>() + m.xs * widths.len() as f32;
        let ideal = (total + m.control_h * 4.0 + 2.0 * m.sm).max(m.control_h * 6.0);
        let width = c.width.limit().unwrap_or(ideal);
        let flow = Self::flow(&widths, &m, width);
        let baseline = super::control_baseline(cx, &look, m.control_h);
        Measured::from((ideal.min(width), flow.height)).with_baseline(baseline)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.input);
        let m = cx.theme.metrics;
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        super::control_frame(cx, &look, cx.px, false);
        let widths = self.widths(cx.text, cx.theme, &look, cx.scale);
        let flow = Self::flow(&widths, &m, cx.bounds.w());
        let fill = look.bg.unwrap_or(look.fg).mix(&look.fg, HOVER_MIX * 2.0);
        let lw = cx.line(1.0);
        for (i, (rel, tag)) in flow.chips.iter().zip(&self.tags).enumerate() {
            let chip = Self::at(*rel, cx.bounds);
            let r = snap(chip, cx.scale);
            let hot = matches!(self.hover, Some(Hit::Chip(j) | Hit::Close(j)) if j == i);
            let bg = if hot {
                fill.mix(&look.fg, HOVER_MIX)
            } else {
                fill
            };
            cx.painter.fill(r, bg);
            let l = cx
                .text
                .layout_cached(tag, cx.theme.text_style(&look), None, cx.scale);
            let (x, y) = super::text_origin(r, px(m.sm, cx.scale), &l);
            cx.painter.text(cx.text, &l, x, y, look.fg);
            let cb = snap(Self::close_box(chip), cx.scale);
            let side = px(cb.h() as f32 * 0.35, 1.0).max(3);
            let (x0, y0) = (cb.x0 + (cb.w() - side) / 2, cb.y0 + (cb.h() - side) / 2);
            let colour = if self.hover == Some(Hit::Close(i)) {
                look.fg
            } else {
                look.muted
            };
            self.cross.draw(
                cx.painter,
                PxRect::new(x0, y0, x0 + side, y0 + side),
                colour,
                Some(lw as f32),
                |side, _| super::search::cross(side, lw as f32),
            );
        }
        let entry = Self::at(flow.entry, cx.bounds);
        let focused = cx.focused;
        cx.part(entry, focused, false, |p| self.input.paint(p));
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let flow = self.current_flow(cx);
        match ev {
            Input::PointerMove { x, y } => {
                let h = self.hit(&flow, cx.bounds, *x, *y);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                self.forward(cx, &flow, ev) || h.is_some()
            }
            Input::PointerEnter => false,
            Input::PointerLeave => {
                if self.hover.take().is_some() {
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => match self.hit(&flow, cx.bounds, *x, *y) {
                Some(Hit::Close(i)) => {
                    self.remove(cx, i);
                    cx.request_focus();
                    true
                }
                Some(Hit::Entry) => self.forward(cx, &flow, ev),
                _ => {
                    cx.request_focus();
                    true
                }
            },
            Input::Release { .. } => self.forward(cx, &flow, ev),
            Input::Key(k) if !k.mods.ctrl && !k.mods.logo => {
                let empty = self.input.value().is_empty();
                let typed = k.text.as_deref();
                match k.key {
                    Key::Enter if !empty => {
                        let t = self.input.value().to_string();
                        self.add(cx, &t)
                    }
                    Key::Enter => false,
                    Key::Backspace if empty && !self.tags.is_empty() => {
                        self.remove(cx, self.tags.len() - 1);
                        true
                    }
                    Key::Down if !k.mods.shift => {
                        self.open(cx);
                        true
                    }
                    Key::Tab if !k.mods.shift && !k.mods.alt => self.complete(cx),
                    _ if matches!(typed, Some("," | ";")) => {
                        let t = self.input.value().to_string();
                        self.add(cx, &t);
                        true
                    }
                    _ => self.forward(cx, &flow, ev),
                }
            }
            Input::Popup(r) => {
                if let PopupResult::Index(i) = r
                    && let Some(tag) = self.shown.get(*i).cloned()
                {
                    self.add(cx, &tag);
                }
                cx.request_focus();
                cx.repaint();
                true
            }
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                self.forward(cx, &flow, ev)
            }
            _ => self.forward(cx, &flow, ev),
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        match self.hover {
            Some(Hit::Close(_)) => CursorShape::Pointer,
            _ => CursorShape::Text,
        }
    }

    fn invalidate(&mut self) {
        self.input.invalidate();
        self.cross.clear();
    }

    fn access(&self) -> Access {
        Access {
            role: Role::TextInput,
            value: Some(self.tags.join(", ")),
            ..self.input.access()
        }
    }

    fn ime(&self) -> Option<ImeState> {
        self.input.ime()
    }
}
