//! Page stacks: [`Tabs`] (a strip of titles on top) and [`SidebarStack`]
//! (a list of categories on the left). Both are containers whose children
//! are the pages, one per title, in order: all pages exist all the time
//! (their widgets keep ids and state), only the selected one is laid out,
//! painted, hit, focused and exported ([`Widget::stack_page`]). Switching
//! is a relayout, never a rebuild.
//!
//! ```no_run
//! # use rot_ui::*;
//! # let mut ui = Ui::new(&theme::builtin_tokens());
//! let tabs = ui.add(ui.root(), Tabs::new(["General", "Advanced"]), Layout::column().grow(1.0));
//! let general = ui.add(tabs, Container::new(), Layout::column());
//! let advanced = ui.add(tabs, Container::new(), Layout::column());
//! ```
//!
//! Selection: click, arrows / Home / End on the focused strip, and
//! Ctrl+PageUp / Ctrl+PageDown (Ctrl+Tab / Ctrl+Shift+Tab) from anywhere
//! inside; [`Event::SelectionChanged`] tells the app.

use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, KeyPress, PaintCx, Role, Widget};

use super::text_origin;

/// What both stacks share: titles, the selection, the shown subset and
/// per-title text and boxes.
struct Entries {
    titles: Vec<String>,
    selected: usize,
    /// Titles shown (all when `None`): a sidebar search.
    filter: Option<Vec<usize>>,
    hover: Option<usize>,
    text: Vec<TextLayout>,
    text_scale: f32,
    /// Title boxes, logical, relative to the widget; `None` when filtered
    /// out.
    rects: Vec<Option<Bounds>>,
}

impl Entries {
    fn new<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> Entries {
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

    fn ensure_text(&mut self, cx_text: &mut rot_text::TextSystem, theme: &crate::Theme, s: f32) {
        if self.text_scale == s && self.text.len() == self.titles.len() {
            return;
        }
        let st = theme.text_style(&theme.label);
        self.text = self
            .titles
            .iter()
            .map(|t| cx_text.layout(t, &st, None, s))
            .collect();
        self.text_scale = s;
    }

    fn at(&self, x: f32, y: f32, b: Bounds) -> Option<usize> {
        self.rects
            .iter()
            .position(|r| r.is_some_and(|r| r.translate(b.x0, b.y0).contains(x, y)))
    }

    fn set(&mut self, i: usize) -> bool {
        if i >= self.titles.len() || i == self.selected {
            return false;
        }
        self.selected = i;
        true
    }

    fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        if self.set(i) {
            cx.emit(Event::SelectionChanged(cx.id, i));
            cx.relayout();
        }
        cx.repaint();
    }

    /// The visible entry `step` places from the selection (wrapping when
    /// `wrap`).
    fn step(&self, step: isize, wrap: bool) -> Option<usize> {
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
        Some(v[t as usize])
    }

    /// Keys every stack handles: arrows (`prev`/`next` per orientation)
    /// and Home/End when the strip is focused; Ctrl+PageUp/PageDown and
    /// Ctrl+(Shift+)Tab from anywhere inside.
    fn key(&mut self, cx: &mut Cx<'_>, k: &KeyPress, prev: Key, next: Key) -> bool {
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

    /// Paint entry `i` in `rp`: the selected one inverted, the hovered one
    /// in the hover shade; `pad` physical px before the text.
    fn paint_entry(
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
            let (x, y) = text_origin(rp, pad, l, cx.scale);
            cx.painter.text(cx.text, l, x, y, fg);
        }
    }

    fn access(&self, role: Role) -> Access {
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

/// Tabbed pages: a strip of titles on top, one child page per title.
pub struct Tabs {
    e: Entries,
    strip_h: f32,
}

impl Tabs {
    pub fn new<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> Tabs {
        Tabs {
            e: Entries::new(titles),
            strip_h: 0.0,
        }
    }
    /// The selected page.
    pub fn value(&self) -> usize {
        self.e.selected
    }
    /// Show page `i`; true if it changed.
    pub fn set_value(&mut self, i: usize) -> bool {
        self.e.set(i)
    }
    pub fn titles(&self) -> &[String] {
        &self.e.titles
    }
    /// Rename tab `i`; true if it changed.
    pub fn set_title(&mut self, i: usize, t: impl Into<String>) -> bool {
        let t = t.into();
        match self.e.titles.get_mut(i) {
            Some(old) if *old != t => {
                *old = t;
                self.e.text.clear();
                true
            }
            _ => false,
        }
    }
}

impl Widget for Tabs {
    fn measure(&mut self, cx: &mut Cx<'_>, _max_w: Option<f32>) -> (f32, f32) {
        self.e.ensure_text(cx.text, cx.theme, cx.scale);
        let look = cx.look(&cx.theme.header);
        let h = cx.theme.metrics.control_h;
        let mut x = 0.0;
        self.e.rects = self
            .e
            .text
            .iter()
            .map(|t| {
                let w = t.width().ceil() + 2.0 * look.pad_x.max(cx.theme.metrics.md);
                let r = Bounds::new(x, 0.0, x + w, h);
                x += w;
                Some(r)
            })
            .collect();
        self.strip_h = h;
        (x, h)
    }

    fn inset(&self) -> [f32; 4] {
        [0.0, self.strip_h, 0.0, 0.0]
    }

    fn stack_page(&self) -> Option<usize> {
        Some(self.e.selected)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.header);
        let s = cx.scale;
        self.e.ensure_text(cx.text, cx.theme, s);
        let b = cx.bounds;
        let strip = snap(Bounds::new(b.x0, b.y0, b.x1, b.y0 + self.strip_h), s);
        // The strip's empty part and the line under it.
        let win = cx.look(&cx.theme.window);
        if let Some(bg) = win.bg {
            cx.painter.fill(strip, bg);
        }
        let lw = cx.line(cx.theme.metrics.border);
        cx.painter.fill(
            PxRect::new(strip.x0, strip.y1 - lw, strip.x1, strip.y1),
            look.border,
        );
        let bw = cx.line(cx.theme.metrics.bevel);
        let pad = px(look.pad_x.max(cx.theme.metrics.md), s);
        for i in 0..self.e.titles.len() {
            let Some(Some(r)) = self.e.rects.get(i) else {
                continue;
            };
            let rp = snap(r.translate(b.x0, b.y0), s);
            cx.painter
                .bevel(rp, bw, true, look.bevel_light, look.bevel_dark);
            self.e.paint_entry(cx, &look, i, rp.inset(bw), pad - bw);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if let Input::Key(k) = ev {
            return self.e.key(cx, k, Key::Left, Key::Right);
        }
        self.e.pointer(cx, ev).unwrap_or(false)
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

/// Category pages: a list of titles on the left, one child page per
/// title (Rot Settings, Rot Monitor). Entries can be filtered (search).
pub struct SidebarStack {
    e: Entries,
    width: Option<f32>,
    side_w: f32,
}

impl SidebarStack {
    pub fn new<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> SidebarStack {
        SidebarStack {
            e: Entries::new(titles),
            width: None,
            side_w: 0.0,
        }
    }
    /// Fixed sidebar width (logical px); the widest title otherwise.
    pub fn sidebar_width(mut self, w: f32) -> SidebarStack {
        self.width = Some(w);
        self
    }
    pub fn value(&self) -> usize {
        self.e.selected
    }
    /// Show page `i`; true if it changed.
    pub fn set_value(&mut self, i: usize) -> bool {
        self.e.set(i)
    }
    pub fn titles(&self) -> &[String] {
        &self.e.titles
    }
    /// Show only these entries (`None`: all). The selected page stays
    /// shown even when its entry is filtered out. True if it changed.
    pub fn set_filter(&mut self, f: Option<Vec<usize>>) -> bool {
        if f == self.e.filter {
            return false;
        }
        self.e.filter = f;
        true
    }
}

impl Widget for SidebarStack {
    fn measure(&mut self, cx: &mut Cx<'_>, _max_w: Option<f32>) -> (f32, f32) {
        self.e.ensure_text(cx.text, cx.theme, cx.scale);
        let look = cx.look(&cx.theme.list);
        let m = cx.theme.metrics;
        let pad = look.pad_x.max(m.md);
        let w = self.width.unwrap_or_else(|| {
            self.e
                .text
                .iter()
                .map(|t| t.width().ceil())
                .fold(0.0, f32::max)
                + 2.0 * pad
        });
        let mut y = 0.0;
        let shown: Vec<bool> = (0..self.e.titles.len()).map(|i| self.e.shown(i)).collect();
        self.e.rects = shown
            .iter()
            .map(|on| {
                on.then(|| {
                    let r = Bounds::new(0.0, y, w, y + m.control_h);
                    y += m.control_h;
                    r
                })
            })
            .collect();
        self.side_w = w;
        (w, y)
    }

    fn inset(&self) -> [f32; 4] {
        [self.side_w, 0.0, 0.0, 0.0]
    }

    fn stack_page(&self) -> Option<usize> {
        Some(self.e.selected)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.list);
        let s = cx.scale;
        self.e.ensure_text(cx.text, cx.theme, s);
        let b = cx.bounds;
        let side = snap(Bounds::new(b.x0, b.y0, b.x0 + self.side_w, b.y1), s);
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
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        if let Input::Key(k) = ev {
            return self.e.key(cx, k, Key::Up, Key::Down);
        }
        self.e.pointer(cx, ev).unwrap_or(false)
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
