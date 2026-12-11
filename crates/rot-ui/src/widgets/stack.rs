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
        icon: Option<&str>,
    ) {
        let selected = i == self.selected;
        let (bg, fg) = if selected {
            let (bg, fg, _) = look.selected(cx.focused && cx.window_focused);
            (Some(bg), fg)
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
        let mut lead = pad;
        if let Some(name) = icon {
            let size = cx.theme.metrics.row_icon();
            let w = px(size, cx.scale);
            let area = PxRect::new(rp.x0 + pad, rp.y0, rp.x0 + pad + w, rp.y1);
            super::paint_icon(cx, Some(name), None, size, area, Some(fg));
            lead += w + pad;
        }
        if let Some(l) = self.text.get(i) {
            let (x, y) = text_origin(within(rp, cx.scale), rp, lead, l, cx.scale);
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

const WHEEL_ROWS: f32 = 3.0;

pub struct SidebarStack {
    e: Entries,

    fixed: bool,
    side_w: f32,
    narrow: bool,
    drawer: bool,
    strip: f32,
    strip_hover: bool,

    heads: Vec<(usize, String)>,
    head_text: Vec<TextLayout>,
    head_scale: f32,
    icons: Vec<String>,
    base: Vec<Option<Bounds>>,
    head_base: Vec<Bounds>,
    head_rects: Vec<Bounds>,
    content_h: f32,
    offset: f32,
    reveal: bool,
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
            heads: Vec::new(),
            head_text: Vec::new(),
            head_scale: 0.0,
            icons: Vec::new(),
            base: Vec::new(),
            head_base: Vec::new(),
            head_rects: Vec::new(),
            content_h: 0.0,
            offset: 0.0,
            reveal: true,
        }
    }

    pub fn fixed_width(mut self) -> SidebarStack {
        self.fixed = true;
        self
    }

    pub fn sections<S: Into<String>>(
        mut self,
        heads: impl IntoIterator<Item = (usize, S)>,
    ) -> SidebarStack {
        self.heads = heads.into_iter().map(|(i, t)| (i, t.into())).collect();
        self
    }

    pub fn icons<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> SidebarStack {
        self.icons = names.into_iter().map(Into::into).collect();
        self
    }

    pub fn value(&self) -> usize {
        self.e.selected
    }

    pub fn set_value(&mut self, i: usize) -> bool {
        self.reveal = true;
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

    fn icon_of(&self, i: usize) -> Option<&str> {
        self.icons
            .get(i)
            .map(String::as_str)
            .filter(|n| !n.is_empty())
    }

    fn ensure_heads(&mut self, cx_text: &mut rot_text::TextSystem, theme: &crate::Theme, s: f32) {
        if self.head_text.len() == self.heads.len() && self.head_scale == s {
            return;
        }
        self.head_scale = s;
        let st = theme.text_style(&theme.label);
        self.head_text = self
            .heads
            .iter()
            .map(|(_, t)| cx_text.layout(t, st, None, s))
            .collect();
    }

    fn place(&mut self, view_h: f32) {
        let max = (self.content_h - view_h).max(0.0);
        if self.reveal {
            if let Some(Some(r)) = self.base.get(self.e.selected) {
                if r.y0 < self.offset {
                    self.offset = r.y0;
                } else if r.y1 > self.offset + view_h {
                    self.offset = r.y1 - view_h;
                }
            }
            if view_h > 0.0 {
                self.reveal = false;
            }
        }
        self.offset = self.offset.clamp(0.0, max);
        let dy = self.offset;
        self.e.rects = self
            .base
            .iter()
            .map(|r| r.map(|r| r.translate(0.0, -dy)))
            .collect();
        self.head_rects = self
            .head_base
            .iter()
            .map(|r| r.translate(0.0, -dy))
            .collect();
    }

    fn jump_section(&mut self, cx: &mut Cx<'_>, forward: bool) {
        let at = self.e.selected;
        let starts: Vec<usize> = self
            .heads
            .iter()
            .map(|(i, _)| *i)
            .filter(|i| self.e.shown(*i))
            .collect();
        let here = starts.iter().rposition(|s| *s <= at);
        let to = if forward {
            here.map_or(starts.first(), |h| starts.get(h + 1))
        } else {
            match here {
                Some(h) if starts.get(h).is_some_and(|s| *s < at) => starts.get(h),
                Some(h) => h.checked_sub(1).and_then(|p| starts.get(p)),
                None => None,
            }
        };
        if let Some(t) = to.copied() {
            self.reveal = true;
            self.e.choose(cx, t);
        }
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
        self.ensure_heads(cx.text, cx.theme, cx.scale);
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
        let lead = if self.icons.is_empty() {
            0.0
        } else {
            m.row_icon() + pad
        };
        let w = if narrow {
            FILL
        } else if self.fixed {
            m.sidebar_w
        } else {
            let titles = self
                .e
                .text
                .iter()
                .map(|t| t.width().ceil() + lead)
                .fold(0.0, f32::max);
            let heads = self
                .head_text
                .iter()
                .map(|t| t.width().ceil())
                .fold(0.0, f32::max);
            titles.max(heads) + 2.0 * pad
        };
        let row_h = device_step(m.control_h, cx.scale);
        let mut y = 0.0;
        let listed = !self.narrow || self.drawer;
        self.head_base.clear();
        let mut base = Vec::with_capacity(self.e.titles.len());
        for i in 0..self.e.titles.len() {
            let on = listed && self.e.shown(i);
            if on {
                for _ in self.heads.iter().filter(|(h, _)| *h == i) {
                    self.head_base
                        .push(Bounds::new(self.strip, y, w, y + row_h));
                    y += row_h;
                }
            }
            base.push(on.then(|| {
                let r = Bounds::new(self.strip, y, w, y + row_h);
                y += row_h;
                r
            }));
        }
        self.base = base;
        self.content_h = y;
        self.side_w = w;
        if self.narrow {
            return Chrome {
                inset: [self.strip, 0.0, 0.0, 0.0],
                min: (0.0, 0.0),
            };
        }
        Chrome {
            inset: [w + m.md, 0.0, 0.0, 0.0],
            min: (0.0, row_h),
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
        self.ensure_heads(cx.text, cx.theme, s);
        let b = cx.bounds;
        if self.narrow {
            let strip = Bounds::new(b.x0, b.y0, b.x0 + self.strip, b.y1);
            if !self.drawer {
                paint_toggle(cx, strip, self.strip_hover, false);
                return;
            }
        }
        self.place(b.h());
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
        let clip = cx.painter.clip();
        cx.painter.set_clip(clip.intersect(&side));
        for (r, l) in self.head_rects.iter().zip(&self.head_text) {
            let rp = snap(r.translate(b.x0, b.y0), s);
            if !rp.intersects(&side) {
                continue;
            }
            let (x, y) = text_origin(within(rp, s), rp, pad, l, s);
            cx.painter.text(cx.text, l, x, y, look.muted);
        }
        for i in 0..self.e.titles.len() {
            let Some(Some(r)) = self.e.rects.get(i) else {
                continue;
            };
            let mut rp = snap(r.translate(b.x0, b.y0), s);
            if !rp.intersects(&side) {
                continue;
            }
            rp.x1 = rp.x1.min(side.x1 - lw);
            self.e.paint_entry(cx, &look, i, rp, pad, self.icon_of(i));
        }
        cx.painter.set_clip(clip);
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
        self.place(cx.bounds.h());
        let before = self.e.selected;
        let used = match ev {
            Input::Key(k)
                if cx.focused
                    && k.mods == Mods::default()
                    && matches!(k.key, Key::PageUp | Key::PageDown) =>
            {
                self.jump_section(cx, k.key == Key::PageDown);
                true
            }
            Input::Key(k) => {
                let used = self.e.key(cx, k, Key::Up, Key::Down);
                if used {
                    self.reveal = true;
                }
                used
            }
            Input::Scroll { dy, steps120_y, .. } => {
                let row = self.e.rects.iter().flatten().next().map_or(0.0, |r| r.h());
                let delta = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0 * WHEEL_ROWS * row
                } else {
                    *dy
                };
                let max = (self.content_h - cx.bounds.h()).max(0.0);
                let o = (self.offset + delta).clamp(0.0, max);
                if o != self.offset {
                    self.offset = o;
                    cx.repaint();
                }
                max > 0.0
            }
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
        self.head_text.clear();
    }

    fn access(&self) -> Access {
        self.e.access(Role::TabList)
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Index(Some(self.e.selected)))
    }
}
