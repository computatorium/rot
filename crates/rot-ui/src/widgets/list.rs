use crate::widget::{Constraint, MeasureCx, Measured};
use std::collections::HashMap;

use rot_text::{Align, TextLayout};

use crate::geom::{Bounds, PxRect, px, snap};
use crate::scrollbar::{self, Part, Thumb};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

/// One row: primary text and optional secondary text (right-aligned,
/// muted).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListRow {
    pub text: String,
    pub detail: Option<String>,
    /// Icon name (or absolute path) before the text.
    pub icon: Option<String>,
}

impl ListRow {
    pub fn new(text: impl Into<String>) -> ListRow {
        ListRow {
            text: text.into(),
            detail: None,
            icon: None,
        }
    }
    pub fn icon(mut self, name: impl Into<String>) -> ListRow {
        self.icon = Some(name.into());
        self
    }
    pub fn detail(mut self, d: impl Into<String>) -> ListRow {
        self.detail = Some(d.into());
        self
    }
}

/// Virtualized single-selection list. Only rows inside the viewport are
/// shaped and painted; their text layouts are cached while visible, so
/// memory and paint time are bounded by the viewport, not the row count.
/// Owns its scroll offset (rows are fixed height).
pub struct List {
    rows: Vec<ListRow>,
    selected: Option<usize>,
    offset: f32,
    visible_rows: usize,
    activate_on_click: bool,
    focusable: bool,
    hover_row: Option<usize>,
    press_row: Option<usize>,
    row_h: f32,
    view_h: f32,
    top: f32,
    cache: HashMap<usize, (TextLayout, Option<TextLayout>)>,
    cache_scale: f32,
    /// Scrollbar strip and thumb of the last paint (physical).
    bar: Option<(PxRect, Thumb)>,
    /// Grab offset inside the thumb while dragging it.
    bar_grab: Option<i32>,
}

/// Wheel scroll in rows per detent.
const ROWS_PER_DETENT: f32 = 3.0;

impl List {
    pub fn new(rows: Vec<ListRow>) -> List {
        List {
            selected: if rows.is_empty() { None } else { Some(0) },
            rows,
            offset: 0.0,
            visible_rows: 8,
            activate_on_click: false,
            focusable: true,
            hover_row: None,
            press_row: None,
            row_h: 0.0,
            view_h: 0.0,
            top: 0.0,
            cache: HashMap::new(),
            cache_scale: 0.0,
            bar: None,
            bar_grab: None,
        }
    }

    /// Rows the list asks for in its intrinsic height.
    pub fn visible_rows(mut self, n: usize) -> List {
        self.visible_rows = n.max(1);
        self
    }

    /// A single click activates (launchers, pickers); default is double
    /// click.
    pub fn activate_on_click(mut self, yes: bool) -> List {
        self.activate_on_click = yes;
        self
    }

    /// Leave the list out of the Tab chain (driven from a search field).
    pub fn focusable(mut self, yes: bool) -> List {
        self.focusable = yes;
        self
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn row(&self, i: usize) -> Option<&ListRow> {
        self.rows.get(i)
    }

    /// Replace all rows; selection resets to the first row, scroll to top.
    /// True if the rows differ.
    pub fn set_rows(&mut self, rows: Vec<ListRow>) -> bool {
        if rows == self.rows {
            return false;
        }
        self.selected = if rows.is_empty() { None } else { Some(0) };
        self.rows = rows;
        self.offset = 0.0;
        self.hover_row = None;
        self.cache.clear();
        true
    }

    pub fn value(&self) -> Option<usize> {
        self.selected
    }

    /// Select a row and scroll it into view; true if it changed.
    pub fn set_value(&mut self, i: Option<usize>) -> bool {
        let i = i.filter(|i| *i < self.rows.len());
        let changed = i != self.selected;
        self.selected = i;
        if let Some(i) = self.selected {
            self.ensure_visible(i);
        }
        changed
    }

    /// Move the selection by `delta` rows, clamped to the ends.
    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.selected.unwrap_or(0) as isize;
        let n = (cur + delta).clamp(0, self.rows.len() as isize - 1);
        self.set_value(Some(n as usize));
    }

    fn page(&self) -> isize {
        if self.row_h > 0.0 {
            ((self.view_h / self.row_h).floor() as isize - 1).max(1)
        } else {
            self.visible_rows as isize
        }
    }

    fn max_offset(&self) -> f32 {
        (self.rows.len() as f32 * self.row_h - self.view_h).max(0.0)
    }

    fn ensure_visible(&mut self, i: usize) {
        if self.row_h <= 0.0 {
            return;
        }
        let y0 = i as f32 * self.row_h;
        let y1 = y0 + self.row_h;
        if y0 < self.offset {
            self.offset = y0;
        } else if y1 > self.offset + self.view_h {
            self.offset = y1 - self.view_h;
        }
        self.offset = self.offset.clamp(0.0, self.max_offset());
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        if self.row_h <= 0.0 {
            return None;
        }
        let r = ((y - self.top + self.offset) / self.row_h).floor();
        (r >= 0.0 && (r as usize) < self.rows.len()).then_some(r as usize)
    }

    fn set_selected(&mut self, cx: &mut Cx<'_>, i: usize) {
        if self.selected != Some(i) {
            self.set_value(Some(i));
            cx.emit(Event::SelectionChanged(cx.id, i));
        }
        cx.repaint();
    }
}

impl Widget for List {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        self.row_h = cx.theme.metrics.control_h;
        Measured::from((
            cx.theme.metrics.control_h * 8.0,
            self.row_h * self.visible_rows as f32,
        ))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.list);
        let s = cx.scale;
        self.row_h = cx.theme.metrics.control_h;
        self.view_h = cx.bounds.h();
        self.top = cx.bounds.y0;
        self.offset = self.offset.clamp(0.0, self.max_offset());
        if self.cache_scale != s {
            self.cache.clear();
            self.cache_scale = s;
        }
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let sb = cx.look(&cx.theme.scrollbar);
        let total = self.rows.len() as f32 * self.row_h;
        let overflow = total > self.view_h + 0.5;
        let bar_l = if overflow && !sb.overlay {
            cx.theme.metrics.scrollbar
        } else {
            0.0
        };
        self.bar = None;
        if self.rows.is_empty() || self.row_h <= 0.0 {
            return;
        }
        let first = (self.offset / self.row_h).floor() as usize;
        let last =
            (((self.offset + self.view_h) / self.row_h).ceil() as usize).min(self.rows.len());
        self.cache.retain(|k, _| *k >= first && *k < last);
        let clip = cx.painter.clip();
        let list_clip = clip.intersect(&cx.px);
        let pad = crate::geom::px(look.pad_x, s);
        let st = cx.theme.text_style(&look);
        let start;
        let st_detail = if st.align == Align::Start {
            st
        } else {
            start = st.clone().with_align(Align::Start);
            &start
        };
        for i in first..last {
            let y0 = cx.bounds.y0 + i as f32 * self.row_h - self.offset;
            let rb = Bounds::new(cx.bounds.x0, y0, cx.bounds.x1 - bar_l, y0 + self.row_h);
            let rp = snap(rb, s);
            if !rp.intersects(&list_clip) {
                continue;
            }
            cx.painter.set_clip(list_clip.intersect(&rp));
            let selected = self.selected == Some(i);
            let (bg, fg, muted) = if selected {
                (
                    Some(look.selection),
                    look.selection_text,
                    look.selection_text,
                )
            } else if self.hover_row == Some(i) {
                (look.bg_hover, look.fg, look.muted)
            } else {
                (None, look.fg, look.muted)
            };
            if let Some(bg) = bg {
                cx.painter.fill(rp, bg);
            }
            let row = &self.rows[i];
            let e = self.cache.entry(i).or_insert_with(|| {
                (
                    cx.text.layout(&row.text, st, None, s),
                    row.detail
                        .as_ref()
                        .map(|d| cx.text.layout(d, st_detail, None, s)),
                )
            });
            let mut lead = pad;
            if let Some(name) = &row.icon {
                let sz = (self.row_h - 4.0).max(8.0).floor();
                let w = px(sz, s);
                let area = PxRect::new(rp.x0 + pad, rp.y0, rp.x0 + pad + w, rp.y1);
                cx.painter.set_clip(list_clip.intersect(&rp));
                super::paint_icon(cx, Some(name), None, sz, area, None);
                lead += w + pad;
            }
            let (tx, ty) = super::text_origin(rp, lead, &e.0, s);
            let mut text_clip = list_clip.intersect(&rp);
            if let Some(d) = &e.1 {
                let dw = (d.width() * s).ceil() as i32;
                let dx = rp.x1 - pad - dw;
                let (_, dy) = super::text_origin(rp, 0, d, s);
                cx.painter.text(cx.text, d, dx as f32, dy, muted);
                text_clip.x1 = text_clip.x1.min(dx - pad);
            }
            cx.painter.set_clip(text_clip);
            cx.painter.text(cx.text, &e.0, tx, ty, fg);
        }
        cx.painter.set_clip(clip);
        if overflow {
            let w = px(cx.theme.metrics.scrollbar, s);
            let strip = PxRect::new(cx.px.x1 - w, cx.px.y0, cx.px.x1, cx.px.y1);
            let min = px(cx.theme.metrics.control_h / 2.0, s);
            if let Some(t) = scrollbar::thumb(strip.h(), self.view_h, total, self.offset, min) {
                cx.painter.set_clip(list_clip);
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    cx.line(cx.theme.metrics.bevel),
                    strip,
                    scrollbar::vertical_rects(strip, t),
                    self.bar_grab.is_some(),
                );
                cx.painter.set_clip(clip);
                self.bar = Some((strip, t));
            }
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Key(k) if !k.mods.ctrl && !k.mods.alt => {
                let target = match k.key {
                    Key::Up => self.selected.map_or(0, |s| s.saturating_sub(1)),
                    Key::Down => self.selected.map_or(0, |s| s + 1),
                    Key::PageUp => self
                        .selected
                        .map_or(0, |s| s.saturating_sub(self.page() as usize)),
                    Key::PageDown => self.selected.map_or(0, |s| s + self.page() as usize),
                    Key::Home => 0,
                    Key::End => self.rows.len().saturating_sub(1),
                    Key::Enter | Key::Space => {
                        if let Some(s) = self.selected {
                            cx.emit(Event::Activated(cx.id, s));
                            return true;
                        }
                        return false;
                    }
                    _ => return false,
                };
                if self.rows.is_empty() {
                    return false;
                }
                self.set_selected(cx, target.min(self.rows.len() - 1));
                true
            }
            Input::Scroll { dy, steps120_y, .. } => {
                let delta = if *steps120_y != 0 {
                    *steps120_y as f32 / 120.0 * ROWS_PER_DETENT * self.row_h
                } else {
                    *dy
                };
                let o = (self.offset + delta).clamp(0.0, self.max_offset());
                if o != self.offset {
                    self.offset = o;
                    cx.repaint();
                }
                true
            }
            Input::PointerMove { y, .. } if self.bar_grab.is_some() => {
                if let (Some(g), Some((strip, t))) = (self.bar_grab, self.bar) {
                    let at = px(*y, cx.scale) - strip.y0 - g;
                    let o = scrollbar::offset_at(strip.h(), t.len, at, self.max_offset());
                    if o != self.offset {
                        self.offset = o;
                        cx.repaint();
                    }
                }
                true
            }
            Input::PointerMove { y, .. } => {
                let r = self.row_at(*y);
                if r != self.hover_row {
                    self.hover_row = r;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                self.hover_row = None;
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if self
                .bar
                .is_some_and(|(strip, _)| px(*x, cx.scale) >= strip.x0) =>
            {
                if let Some((strip, t)) = self.bar {
                    let at = px(*y, cx.scale) - strip.y0;
                    match scrollbar::part(t, at) {
                        Part::Thumb => self.bar_grab = Some(at - t.pos),
                        p => {
                            self.offset = scrollbar::page_to(
                                self.offset,
                                self.view_h,
                                self.row_h,
                                self.max_offset(),
                                p,
                            );
                        }
                    }
                    cx.repaint();
                }
                self.press_row = None;
                true
            }
            Input::Press {
                button: BUTTON_LEFT,
                y,
                count,
                ..
            } => {
                self.press_row = self.row_at(*y);
                if let Some(r) = self.press_row {
                    self.set_selected(cx, r);
                    if *count == 2 && !self.activate_on_click {
                        cx.emit(Event::Activated(cx.id, r));
                    }
                }
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                y,
                inside,
                ..
            } => {
                if self.bar_grab.take().is_some() {
                    cx.repaint();
                    return true;
                }
                if let Some(r) = self.row_at(*y)
                    && self.activate_on_click
                    && *inside
                    && Some(r) == self.press_row
                {
                    cx.emit(Event::Activated(cx.id, r));
                }
                self.press_row = None;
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
        self.focusable
    }

    fn invalidate(&mut self) {
        self.cache.clear();
    }

    fn access(&self) -> Access {
        let mut items = Vec::new();
        if self.row_h > 0.0 && !self.rows.is_empty() {
            let first = (self.offset / self.row_h).floor() as usize;
            let last =
                (((self.offset + self.view_h) / self.row_h).ceil() as usize).min(self.rows.len());
            for i in first..last {
                let y0 = self.top + i as f32 * self.row_h - self.offset;
                items.push((
                    self.rows[i].text.clone(),
                    self.selected == Some(i),
                    Bounds::new(0.0, y0, 0.0, y0 + self.row_h),
                ));
            }
        }
        Access {
            role: Role::List,
            items,
            ..Access::default()
        }
    }
}
