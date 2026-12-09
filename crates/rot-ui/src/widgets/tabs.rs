//! [`Tabs`]: a strip of titles on top and one child page per title (see
//! the page-stack notes in `stack.rs`: pages keep their state, only the
//! selected one is laid out).
//!
//! Titles can be inserted and removed at runtime (the app adds or removes
//! the matching page with [`crate::Ui::insert`] / [`crate::Ui::remove`]),
//! be closable (× button or middle click: [`Event::TabCloseRequested`], the
//! app decides), carry a tooltip (the full path of a document) and overflow:
//! when the titles do not fit, the strip scrolls (arrows, wheel, selecting a
//! tab reveals it) and a "»" button opens a menu of all titles.
//!
//! Strip geometry ([`strip_layout`]) is pure and tested; the widget keeps
//! behaviour (selection, close, scroll), the layout cache and drawing apart.

use crate::widget::{Chrome, MeasureCx};
use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_MIDDLE, Cx, Event, Input, Key, PaintCx, Role, Widget,
};

use super::stack::Entries;
use super::toolbar::menu_label;
use super::{Menu, MenuItem, MenuPanel, text_origin, within};

/// One laid-out strip: where each title sits along the strip (content
/// coordinates, before scrolling) and how much of it is visible.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripLayout {
    /// `(start, end)` of every title.
    pub tabs: Vec<(f32, f32)>,
    /// Sum of the title widths.
    pub total: f32,
    /// Width of the tab viewport: the widget width, less the three
    /// overflow buttons when the titles do not fit.
    pub viewport: f32,
    pub overflow: bool,
}

impl StripLayout {
    /// Largest scroll offset.
    pub fn max_scroll(&self) -> f32 {
        (self.total - self.viewport).max(0.0)
    }

    /// The scroll offset closest to `scroll` that shows title `i` whole
    /// (as much of it as fits).
    pub fn reveal(&self, scroll: f32, i: usize) -> f32 {
        let Some(&(a, b)) = self.tabs.get(i) else {
            return scroll.clamp(0.0, self.max_scroll());
        };
        let s = if a < scroll {
            a
        } else if b > scroll + self.viewport {
            if b - a > self.viewport {
                a
            } else {
                b - self.viewport
            }
        } else {
            scroll
        };
        s.clamp(0.0, self.max_scroll())
    }
}

/// Lay the titles (`widths`) out in a strip `width` wide; `button` is the
/// side of each of the three overflow buttons (left, right, "»").
pub fn strip_layout(widths: &[f32], width: f32, button: f32) -> StripLayout {
    let mut x = 0.0;
    let tabs: Vec<(f32, f32)> = widths
        .iter()
        .map(|w| {
            let r = (x, x + w);
            x += w;
            r
        })
        .collect();
    let overflow = x > width;
    let viewport = if overflow {
        (width - 3.0 * button).max(0.0)
    } else {
        width
    };
    StripLayout {
        tabs,
        total: x,
        viewport,
        overflow,
    }
}

/// What the pointer can be over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Tab(usize),
    Close(usize),
    ScrollLeft,
    ScrollRight,
    More,
}

/// Glyphs of the close and overflow buttons.
const MARKS: [&str; 4] = ["\u{d7}", "\u{2039}", "\u{203a}", "\u{bb}"];

/// Tabbed pages: a strip of titles on top, one child page per title.
pub struct Tabs {
    e: Entries,
    strip_h: f32,
    closable: bool,
    tips: Vec<Option<String>>,
    strip: StripLayout,
    /// Scroll offset of the strip (logical px).
    scroll: f32,
    /// Bring the selected title into view at the next layout.
    reveal: bool,
    /// What `strip` was laid out for (width, scale); `None`: stale.
    strip_key: Option<(f32, f32)>,
    hot: Option<Part>,
    /// Press that may become a click: the part and the button.
    pressed: Option<(Part, u32)>,
    /// The widget's box at the last paint or input (for tooltips).
    at: Bounds,
    marks: Vec<TextLayout>,
    marks_scale: f32,
}

impl Tabs {
    pub fn new<S: Into<String>>(titles: impl IntoIterator<Item = S>) -> Tabs {
        let e = Entries::new(titles);
        let n = e.titles.len();
        Tabs {
            e,
            strip_h: 0.0,
            closable: false,
            tips: vec![None; n],
            strip: StripLayout::default(),
            scroll: 0.0,
            reveal: true,
            strip_key: None,
            hot: None,
            pressed: None,
            at: Bounds::default(),
            marks: Vec::new(),
            marks_scale: 0.0,
        }
    }
    /// Show a × button on every title ([`Event::TabCloseRequested`]).
    pub fn closable(mut self, c: bool) -> Tabs {
        self.closable = c;
        self.strip_key = None;
        self
    }
    /// The selected page.
    pub fn value(&self) -> usize {
        self.e.selected
    }
    /// Show page `i`; true if it changed.
    pub fn set_value(&mut self, i: usize) -> bool {
        let changed = self.e.set(i);
        self.reveal |= changed;
        changed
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
                self.strip_key = None;
                true
            }
            _ => false,
        }
    }
    /// Add a title at `i` (the end when past it). The selection stays on
    /// the page it was on; select the new one with [`Tabs::set_value`]. Add
    /// the page with [`crate::Ui::insert`] at the same index.
    pub fn insert(&mut self, i: usize, title: impl Into<String>) {
        let i = i.min(self.e.titles.len());
        let was_empty = self.e.titles.is_empty();
        self.e.titles.insert(i, title.into());
        self.tips.insert(i, None);
        if !was_empty && i <= self.e.selected {
            self.e.selected += 1;
        }
        self.after_edit();
    }
    /// Remove title `i` (nothing when out of range). The selection follows
    /// its page; removing the selected title selects the next one (the
    /// previous one for the last). Remove the page with
    /// [`crate::Ui::remove`].
    pub fn remove(&mut self, i: usize) {
        if i >= self.e.titles.len() {
            return;
        }
        self.e.titles.remove(i);
        self.tips.remove(i);
        let last = self.e.titles.len().saturating_sub(1);
        if i < self.e.selected {
            self.e.selected -= 1;
        }
        self.e.selected = self.e.selected.min(last);
        self.after_edit();
    }
    /// Text shown while the pointer rests on title `i` (a document's full
    /// path); true if it changed.
    pub fn set_tooltip(&mut self, i: usize, t: Option<String>) -> bool {
        match self.tips.get_mut(i) {
            Some(old) if *old != t => {
                *old = t;
                true
            }
            _ => false,
        }
    }

    fn after_edit(&mut self) {
        self.e.text.clear();
        self.e.hover = None;
        self.hot = None;
        self.pressed = None;
        self.reveal = true;
        self.strip_key = None;
    }

    fn ensure_marks(&mut self, cx_text: &mut rot_text::TextSystem, theme: &crate::Theme, s: f32) {
        if self.marks_scale == s && !self.marks.is_empty() {
            return;
        }
        let st = theme.text_style(&theme.label);
        self.marks = MARKS
            .iter()
            .map(|m| cx_text.layout(m, st, None, s))
            .collect();
        self.marks_scale = s;
    }

    /// Width of title `i`'s box: text, padding and the close button.
    fn title_widths(&self, theme: &crate::Theme, look: &crate::Look) -> impl Iterator<Item = f32> {
        let m = &theme.metrics;
        let pad = look.pad_x.max(m.md);
        let close = if self.closable {
            self.close_w(m.control_h) + m.xs
        } else {
            0.0
        };
        self.e
            .text
            .iter()
            .map(move |t| t.width().ceil() + 2.0 * pad + close)
    }

    /// Lay the strip out for `width` (only when that, the scale or the
    /// titles changed) and keep the scroll offset valid.
    fn relayout(&mut self, theme: &crate::Theme, look: &crate::Look, width: f32) {
        let key = (width, self.e.text_scale);
        if self.strip_key != Some(key) {
            let widths: Vec<f32> = self.title_widths(theme, look).collect();
            self.strip = strip_layout(&widths, width, theme.metrics.control_h);
            self.strip_key = Some(key);
            self.reveal = true;
        }
        if std::mem::take(&mut self.reveal) {
            self.scroll = self.strip.reveal(self.scroll, self.e.selected);
        }
        self.scroll = self.scroll.clamp(0.0, self.strip.max_scroll());
    }

    fn close_w(&self, h: f32) -> f32 {
        h * 0.6
    }

    /// A part's box in window coordinates, clipped to the viewport for
    /// titles; `None` when it is scrolled out of sight or not there.
    fn part_bounds(&self, p: Part, b: Bounds, h: f32, xs: f32) -> Option<Bounds> {
        let top = b.y0;
        let view = (b.x0, b.x0 + self.strip.viewport);
        let tab = |i: usize| -> Option<(f32, f32)> {
            let &(a, z) = self.strip.tabs.get(i)?;
            let (x0, x1) = (b.x0 + a - self.scroll, b.x0 + z - self.scroll);
            (x1 > view.0 && x0 < view.1).then_some((x0, x1))
        };
        let button = |k: f32| {
            self.strip.overflow.then(|| {
                let x0 = view.1 + k * h;
                Bounds::new(x0, top, x0 + h, top + h)
            })
        };
        match p {
            Part::Tab(i) => {
                let (x0, x1) = tab(i)?;
                Some(Bounds::new(x0.max(view.0), top, x1.min(view.1), top + h))
            }
            Part::Close(i) => {
                let (_, x1) = tab(i)?;
                let w = self.close_w(h);
                let (cx1, cy) = (x1 - xs, top + (h - w) / 2.0);
                let r = Bounds::new(cx1 - w, cy, cx1, cy + w);
                (r.x0 >= view.0 && r.x1 <= view.1).then_some(r)
            }
            Part::ScrollLeft => button(0.0),
            Part::ScrollRight => button(1.0),
            Part::More => button(2.0),
        }
    }

    fn hit(&self, x: f32, y: f32, b: Bounds, h: f32, xs: f32) -> Option<Part> {
        if y < b.y0 || y >= b.y0 + h {
            return None;
        }
        let at = |p| {
            self.part_bounds(p, b, h, xs)
                .filter(|r| r.contains(x, y))
                .map(|_| p)
        };
        [Part::ScrollLeft, Part::ScrollRight, Part::More]
            .into_iter()
            .find_map(at)
            .or_else(|| {
                (0..self.e.titles.len()).find_map(|i| {
                    let close = if self.closable {
                        at(Part::Close(i))
                    } else {
                        None
                    };
                    close.or_else(|| at(Part::Tab(i)))
                })
            })
    }

    fn scroll_by(&mut self, d: f32) -> bool {
        let s = (self.scroll + d).clamp(0.0, self.strip.max_scroll());
        let changed = s != self.scroll;
        self.scroll = s;
        changed
    }

    fn choose(&mut self, cx: &mut Cx<'_>, i: usize) {
        let before = self.e.selected;
        self.e.choose(cx, i);
        self.reveal |= self.e.selected != before;
        cx.repaint();
    }

    fn open_menu(&mut self, cx: &mut Cx<'_>, anchor: Bounds) {
        let items = self
            .e
            .titles
            .iter()
            .enumerate()
            .map(|(i, t)| MenuItem::new(menu_label(t), "").checkable(i == self.e.selected))
            .collect();
        let panel = MenuPanel::new(Menu::new(items), false, false);
        cx.open_popup(PopupSpec::below(anchor, WidgetPopup::boxed(panel)));
    }

    fn set_hot(&mut self, cx: &mut Cx<'_>, p: Option<Part>) {
        if p != self.hot {
            self.hot = p;
            self.e.hover = match p {
                Some(Part::Tab(i) | Part::Close(i)) => Some(i),
                _ => None,
            };
            cx.repaint();
        }
    }
}

impl Widget for Tabs {
    fn chrome(&mut self, cx: &mut MeasureCx<'_>) -> Chrome {
        self.e.ensure_text(cx.text, cx.theme, cx.scale);
        let h = cx.theme.metrics.control_h;
        self.strip_h = h;
        // Titles that do not fit scroll under arrows, so they ask for no
        // width: the strip's height is the inset.
        Chrome {
            inset: [0.0, h, 0.0, 0.0],
            min: (0.0, 0.0),
        }
    }

    fn stack_page(&self) -> Option<usize> {
        Some(self.e.selected)
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.header);
        let s = cx.scale;
        self.e.ensure_text(cx.text, cx.theme, s);
        self.ensure_marks(cx.text, cx.theme, s);
        let b = cx.bounds;
        self.at = b;
        self.relayout(cx.theme, &look, b.w());
        let m = cx.theme.metrics;
        let (h, xs) = (self.strip_h, m.xs);
        let strip = snap(Bounds::new(b.x0, b.y0, b.x1, b.y0 + h), s);
        // The strip's empty part and the line under it.
        let win = cx.look(&cx.theme.window);
        if let Some(bg) = win.bg {
            cx.painter.fill(strip, bg);
        }
        let lw = cx.line(m.border);
        cx.painter.fill(
            PxRect::new(strip.x0, strip.y1 - lw, strip.x1, strip.y1),
            look.border,
        );
        let bw = cx.line(m.bevel);
        let pad = px(look.pad_x.max(m.md), s);
        let outer = cx.painter.clip();
        let viewport = snap(
            Bounds::new(b.x0, b.y0, b.x0 + self.strip.viewport, b.y0 + h),
            s,
        );
        cx.painter.set_clip(outer.intersect(&viewport));
        for i in 0..self.e.titles.len() {
            // The unclipped box: a scrolled title keeps its full width, the
            // viewport clip cuts it.
            let Some(&(a, z)) = self.strip.tabs.get(i) else {
                continue;
            };
            let full = Bounds::new(
                b.x0 + a - self.scroll,
                b.y0,
                b.x0 + z - self.scroll,
                b.y0 + h,
            );
            if full.x1 <= b.x0 || full.x0 >= b.x0 + self.strip.viewport {
                continue;
            }
            let rp = snap(full, s);
            cx.painter
                .bevel(rp, bw, true, look.bevel_light, look.bevel_dark);
            self.e.paint_entry(cx, &look, i, rp.inset(bw), pad - bw);
            if self.closable
                && let Some(cb) = self.part_bounds(Part::Close(i), b, h, xs)
            {
                let sel = i == self.e.selected;
                let fg = if sel { look.selection_text } else { look.fg };
                let hot = self.hot == Some(Part::Close(i));
                if let Some(mark) = self.marks.first() {
                    paint_mark(cx, mark, snap(cb, s), fg, hot, bw);
                }
            }
        }
        cx.painter.set_clip(outer);
        if self.strip.overflow {
            let can_l = self.scroll > 0.0;
            let can_r = self.scroll < self.strip.max_scroll();
            for (p, mark, on) in [
                (Part::ScrollLeft, 1, can_l),
                (Part::ScrollRight, 2, can_r),
                (Part::More, 3, true),
            ] {
                let Some(r) = self.part_bounds(p, b, h, xs) else {
                    continue;
                };
                let rp = snap(r, s);
                let hot = on && self.hot == Some(p);
                let bg = if hot {
                    look.bg_hover.or(look.bg)
                } else {
                    look.bg
                };
                if let Some(bg) = bg {
                    cx.painter.fill(rp, bg);
                }
                cx.painter
                    .bevel(rp, bw, true, look.bevel_light, look.bevel_dark);
                let fg = if on { look.fg } else { look.muted };
                if let Some(mark) = self.marks.get(mark) {
                    paint_mark(cx, mark, rp, fg, false, bw);
                }
            }
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let b = cx.bounds;
        self.at = b;
        let look = cx.look(&cx.theme.header);
        self.e.ensure_text(cx.text, cx.theme, cx.scale);
        self.relayout(cx.theme, &look, b.w());
        let (h, xs) = (self.strip_h, cx.theme.metrics.xs);
        match ev {
            Input::Key(k) => {
                let before = self.e.selected;
                let used = self.e.key(cx, k, Key::Left, Key::Right);
                self.reveal |= self.e.selected != before;
                if used {
                    cx.repaint();
                }
                used
            }
            Input::PointerMove { x, y } => {
                let p = self.hit(*x, *y, b, h, xs);
                self.set_hot(cx, p);
                false
            }
            Input::PointerLeave => {
                self.set_hot(cx, None);
                false
            }
            Input::Press { button, x, y, .. } => {
                let Some(p) = self.hit(*x, *y, b, h, xs) else {
                    return false;
                };
                if *button == BUTTON_LEFT {
                    cx.request_focus();
                    match p {
                        Part::Tab(i) => self.choose(cx, i),
                        Part::ScrollLeft | Part::ScrollRight => {
                            let d = if p == Part::ScrollLeft { -h } else { h };
                            if self.scroll_by(d * 3.0) {
                                cx.repaint();
                            }
                        }
                        Part::More => {
                            if let Some(a) = self.part_bounds(Part::More, b, h, xs) {
                                self.open_menu(cx, a);
                            }
                        }
                        Part::Close(_) => {}
                    }
                    self.pressed = Some((p, *button));
                    return true;
                }
                if *button == BUTTON_MIDDLE && matches!(p, Part::Tab(_) | Part::Close(_)) {
                    self.pressed = Some((p, *button));
                    return true;
                }
                false
            }
            Input::Release { button, x, y, .. } => {
                let Some((p, pb)) = self.pressed.take() else {
                    return false;
                };
                if pb != *button {
                    return false;
                }
                let over = self.hit(*x, *y, b, h, xs);
                match (p, pb) {
                    (Part::Close(i), BUTTON_LEFT) if over == Some(p) && self.closable => {
                        cx.emit(Event::TabCloseRequested(cx.id, i));
                    }
                    (Part::Tab(i) | Part::Close(i), BUTTON_MIDDLE)
                        if self.closable
                            && matches!(over, Some(Part::Tab(j) | Part::Close(j)) if j == i) =>
                    {
                        cx.emit(Event::TabCloseRequested(cx.id, i));
                    }
                    _ => {}
                }
                true
            }
            Input::Scroll {
                dy, steps120_y, dx, ..
            } => {
                if self.hot.is_none() || !self.strip.overflow {
                    return false;
                }
                let step = h * 3.0;
                let d = if *steps120_y != 0 {
                    step * *steps120_y as f32 / 120.0
                } else if *dy != 0.0 {
                    *dy
                } else {
                    *dx
                };
                if self.scroll_by(d) {
                    cx.repaint();
                }
                true
            }
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(&i) = path.first() {
                    self.choose(cx, i);
                }
                true
            }
            Input::Popup(_) => true,
            Input::FocusIn | Input::FocusOut => {
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        !self.e.titles.is_empty()
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn invalidate(&mut self) {
        self.e.text.clear();
        self.e.text_scale = 0.0;
        self.marks.clear();
        self.marks_scale = 0.0;
        self.reveal = true;
    }

    fn tooltip(&self) -> Option<(String, Bounds)> {
        let Some(Part::Tab(i) | Part::Close(i)) = self.hot else {
            return None;
        };
        let tip = self.tips.get(i)?.clone()?;
        let r = self.part_bounds(Part::Tab(i), self.at, self.strip_h, 0.0)?;
        Some((tip, r))
    }

    fn access(&self) -> Access {
        self.e.access(Role::TabList)
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Index(Some(self.e.selected)))
    }
}

/// A glyph centred in `r`; hot: framed (the close button under the
/// pointer).
fn paint_mark(
    cx: &mut PaintCx<'_, '_>,
    l: &TextLayout,
    r: PxRect,
    fg: rot_theme::Rgba,
    hot: bool,
    bw: i32,
) {
    if hot {
        cx.painter.frame(r, bw, fg);
    }
    let tw = crate::geom::px(l.width(), cx.scale);
    let (x, y) = text_origin(
        within(r, cx.scale),
        r,
        ((r.w() - tw) / 2).max(0),
        l,
        cx.scale,
    );
    cx.painter.text(cx.text, l, x, y, fg);
}

