use crate::widget::{Chrome, MeasureCx};
use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, device_step, px, snap};
use crate::theme::WidthClass;
use crate::widget::{
    Access, BUTTON_LEFT, Cx, Event, Input, Key, KeyPress, Mods, PaintCx, Role, Widget,
};

use super::split::{paint_toggle, toggle_width};
use super::{text_origin, within};

const FILL: f32 = f32::MAX / 4.0;

pub(super) struct Entries {
    pub(super) titles: Vec<String>,
    pub(super) selected: usize,

    filter: Option<Vec<usize>>,
    pub(super) hover: Option<usize>,
    pub(super) text: Vec<TextLayout>,
    pub(super) text_scale: f32,

    pub(super) rects: Vec<Option<Bounds>>,
}

impl Entries {
    pub(super) fn new<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> Entries {
        Entries {
            titles: titles.into_iter().map(Into::into).collect(),
            selected: 0,
            filter: None,
            hover: None,
            text: Vec::new(),
            text_scale: 0.0,
            rects: Vec::new(),
        }
    }

    fn shown(&self, i: usize) -> bool {
        self.filter.as_ref().is_none_or(|f| f.contains(&i))
    }

    fn visible(&self) -> Vec<usize> {
        (0..self.titles.len()).filter(|i| self.shown(*i)).collect()
    }

    pub(super) fn ensure_text(
        &mut self,
        cx_text: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        s: f32,
    ) {
        if self.text_scale == s && self.text.len() == self.titles.len() {
            return;
        }
        let st = theme.text_style(&theme.label);
        self.text = self
            .titles
            .iter()
            .map(|t| cx_text.layout(t, st, None, s))
            .collect();
        self.text_scale = s;
    }

    fn at(&self, x: f32, y: f32, b: Bounds) -> Option<usize> {
        self.rects
            .iter()
            .position(|r| r.is_some_and(|r| r.translate(b.x0, b.y0).contains(x, y)))
    }

    pub(super) fn set(&mut self, i: usize) -> bool {
        if i >= self.titles.len() || i == self.selected {
            return false;
        }
        self.selected = i;
        true
    }

    pub(super) fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        if self.set(i) {
            cx.emit(Event::SelectionChanged(cx.id, i));
            cx.relayout();
        }
        cx.repaint();
    }

    pub(super) fn step(&self, step: isize, wrap: bool) -> Option<usize> {
        let v = self.visible();
        if v.is_empty() {
            return None;
        }
        let pos = v.iter().position(|i| *i == self.selected).unwrap_or(0) as isize;
        let n = v.len() as isize;
        let t = if wrap {
            (pos + step).rem_euclid(n)
        } else {
            (pos + step).clamp(0, n - 1)
        };
        v.get(t as usize).copied()
    }

    pub(super) fn key(&mut self, cx: &mut Cx<'_>, k: &KeyPress, prev: Key, next: Key) -> bool {
        let m = k.mods;
        let t = match k.key {
            Key::PageUp if m.ctrl && !m.shift && !m.alt => self.step(-1, true),
            Key::PageDown if m.ctrl && !m.shift && !m.alt => self.step(1, true),
            Key::Tab if m.ctrl && !m.alt => self.step(if m.shift { -1 } else { 1 }, true),
            _ if !cx.focused || m.ctrl || m.alt => return false,
            k if k == prev => self.step(-1, false),
            k if k == next => self.step(1, false),
            Key::Home => self.step(isize::MIN / 2, false),
            Key::End => self.step(isize::MAX / 2, false),
            _ => return false,
        };
        if let Some(t) = t {
            self.choose(cx, t);
        }
        true
    }

    fn pointer(&mut self, cx: &mut Cx<'_>, ev: &Input) -> Option<bool> {
        match ev {
            Input::PointerMove { x, y } => {
                let h = self.at(*x, *y, cx.bounds);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                Some(false)
            }
            Input::PointerLeave => {
                if self.hover.take().is_some() {
                    cx.repaint();
                }
                Some(false)
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let i = self.at(*x, *y, cx.bounds)?;
                cx.request_focus();
                self.choose(cx, i);
                Some(true)
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => Some(self.at_pointer(cx, ev)),
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                Some(false)
            }
            _ => None,
        }
    }

    fn at_pointer(&self, cx: &Cx<'_>, ev: &Input) -> bool {
        matches!(ev, Input::Release { x, y, .. } if self.at(*x, *y, cx.bounds).is_some())
    }

    pub(super) fn paint_entry(
        &self,
        cx: &mut PaintCx<'_, '_>,
        look: &crate::Look,
        i: usize,
        rp: PxRect,
        pad: i32,
    ) {
        let selected = i == self.selected;
        let (bg, fg) = if selected {
            (Some(look.selection), look.selection_text)
        } else if self.hover == Some(i) {
            (look.bg_hover, look.fg)
        } else {
            (look.bg, look.fg)
        };
        if let Some(bg) = bg {
            cx.painter.fill(rp, bg);
        }
        if selected && cx.focused && cx.window_focused {
            let fw = cx.line(cx.theme.metrics.border);
            cx.painter.frame(rp, fw, look.focus);
        }
        if let Some(l) = self.text.get(i) {
            let (x, y) = text_origin(within(rp, cx.scale), rp, pad, l, cx.scale);
            cx.painter.text(cx.text, l, x, y, fg);
        }
    }

    pub(super) fn access(&self, role: Role) -> Access {
        Access {
            role,
            label: self.titles.get(self.selected).cloned(),
            items: self
                .titles
                .iter()
                .enumerate()
                .filter(|(i, _)| self.shown(*i))
                .map(|(i, t)| (t.clone(), i == self.selected, Bounds::default()))
                .collect(),
            ..Access::default()
        }
    }
}

pub struct SidebarStack {
    e: Entries,

    fixed: bool,
    side_w: f32,
    narrow: bool,
    drawer: bool,
    strip: f32,
    strip_hover: bool,
}

impl SidebarStack {
    pub fn new<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> SidebarStack {
        SidebarStack {
            e: Entries::new(titles),
            fixed: false,
            side_w: 0.0,
            narrow: false,
            drawer: false,
            strip: 0.0,
            strip_hover: false,
        }
    }

    pub fn fixed_width(mut self) -> SidebarStack {
        self.fixed = true;
        self
    }
    pub fn value(&self) -> usize {
        self.e.selected
    }

    pub fn set_value(&mut self, i: usize) -> bool {
        self.e.set(i)
    }
    pub fn titles(&self) -> &[String] {
        &self.e.titles
    }

    pub fn set_filter(&mut self, f: Option<Vec<usize>>) -> bool {
        if f == self.e.filter {
            return false;
        }
        self.e.filter = f;
        true
    }
}

impl SidebarStack {
    fn toggle_drawer(&mut self, cx: &mut Cx<'_>) {
        self.drawer = !self.drawer;
        cx.relayout();
        cx.repaint();
    }

    fn strip_input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> Option<bool> {
        let b = cx.bounds;
        let strip = Bounds::new(b.x0, b.y0, b.x0 + self.strip, b.y1);
        match ev {
            Input::PointerMove { x, y } => {
                let on = strip.contains(*x, *y);
                if on != self.strip_hover {
                    self.strip_hover = on;
                    cx.repaint();
                }
                None
            }
            Input::PointerLeave if self.strip_hover => {
                self.strip_hover = false;
                cx.repaint();
                None
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if strip.contains(*x, *y) => {
                self.toggle_drawer(cx);
                Some(true)
            }
            Input::Key(k) if self.drawer && k.key == Key::Escape && k.mods == Mods::default() => {
                self.toggle_drawer(cx);
                Some(true)
            }
            _ => None,
        }
    }
}

impl Widget for SidebarStack {
    fn chrome(&mut self, cx: &mut MeasureCx<'_>) -> Chrome {
        self.e.ensure_text(cx.text, cx.theme, cx.scale);
        let look = cx.look(&cx.theme.list);
        let m = cx.theme.metrics;
        let narrow = cx.width != WidthClass::Regular;
        if narrow != self.narrow {
            self.narrow = narrow;
            self.drawer = false;
            self.strip_hover = false;
        }
        self.strip = if narrow { toggle_width(&m) } else { 0.0 };
        let pad = look.pad_x.max(m.md);
        let w = if narrow {
            FILL
        } else if self.fixed {
            m.sidebar_w
        } else {
            self.e
                .text
                .iter()
                .map(|t| t.width().ceil())
                .fold(0.0, f32::max)
                + 2.0 * pad
        };
        let row_h = device_step(m.control_h, cx.scale);
        let mut y = 0.0;
        let listed = !self.narrow || self.drawer;
        let shown: Vec<bool> = (0..self.e.titles.len())
            .map(|i| listed && self.e.shown(i))
            .collect();
        self.e.rects = shown
            .iter()
            .map(|on| {
                on.then(|| {
                    let r = Bounds::new(self.strip, y, w, y + row_h);
                    y += row_h;
                    r
                })
            })
            .collect();
        self.side_w = w;
        if self.narrow {
            return Chrome {
                inset: [self.strip, 0.0, 0.0, 0.0],
                min: (0.0, 0.0),
            };
        }
        Chrome {
            inset: [w + m.md, 0.0, 0.0, 0.0],
            min: (0.0, y),
        }
    }

    fn child_shown(&self, index: usize) -> bool {
        !(self.narrow && self.drawer) && index == self.e.selected
    }

    fn wants_global_keys(&self) -> bool {
        self.narrow
    }

    fn global_key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        if !self.narrow || k.key != Key::F(9) || k.mods != Mods::default() {
            return false;
        }
        self.toggle_drawer(cx);
        true
    }

    fn stack_page(&self) -> Option<usize> {
        Some(self.e.selected)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.list);
        let s = cx.scale;
        self.e.ensure_text(cx.text, cx.theme, s);
        let b = cx.bounds;
        if self.narrow {
            let strip = Bounds::new(b.x0, b.y0, b.x0 + self.strip, b.y1);
            if !self.drawer {
                paint_toggle(cx, strip, self.strip_hover, false);
                return;
            }
        }
        let side = snap(
            Bounds::new(b.x0, b.y0, b.x0 + self.side_w.min(b.w()), b.y1),
            s,
        );
        if let Some(bg) = look.bg {
            cx.painter.fill(side, bg);
        }
        let lw = cx.line(cx.theme.metrics.border);
        cx.painter.fill(
            PxRect::new(side.x1 - lw, side.y0, side.x1, side.y1),
            look.border,
        );
        let pad = px(look.pad_x.max(cx.theme.metrics.md), s);
        for i in 0..self.e.titles.len() {
            let Some(Some(r)) = self.e.rects.get(i) else {
                continue;
            };
            let mut rp = snap(r.translate(b.x0, b.y0), s);
            rp.x1 = rp.x1.min(side.x1 - lw);
            self.e.paint_entry(cx, &look, i, rp, pad);
        }
        if self.narrow {
            let strip = Bounds::new(b.x0, b.y0, b.x0 + self.strip, b.y1);
            paint_toggle(cx, strip, self.strip_hover, true);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if self.narrow
            && let Some(used) = self.strip_input(cx, ev)
        {
            return used;
        }
        let before = self.e.selected;
        let used = match ev {
            Input::Key(k) => self.e.key(cx, k, Key::Up, Key::Down),
            _ => self.e.pointer(cx, ev).unwrap_or(false),
        };
        if self.narrow && self.drawer && self.e.selected != before {
            self.toggle_drawer(cx);
        }
        used
    }

    fn focusable(&self) -> bool {
        !self.e.titles.is_empty()
    }

    fn invalidate(&mut self) {
        self.e.text.clear();
        self.e.text_scale = 0.0;
    }

    fn access(&self) -> Access {
        self.e.access(Role::TabList)
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Index(Some(self.e.selected)))
    }
}
