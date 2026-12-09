use std::collections::HashMap;

use rot_text::{Align, TextLayout};

use crate::geom::{Bounds, PxRect, snap};
use crate::widget::{Access, BUTTON_LEFT, Cx, Event, Input, Key, PaintCx, Role, Widget};

/// One row: primary text and optional secondary text (right-aligned,
/// muted).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListRow {
    pub text: String,
    pub detail: Option<String>,
}

impl ListRow {
    pub fn new(text: impl Into<String>) -> ListRow {
        ListRow {
            text: text.into(),
            detail: None,
        }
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
    pub fn set_rows(&mut self, rows: Vec<ListRow>) {
        self.selected = if rows.is_empty() { None } else { Some(0) };
        self.rows = rows;
        self.offset = 0.0;
        self.hover_row = None;
        self.cache.clear();
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Select a row and scroll it into view.
    pub fn select(&mut self, i: Option<usize>) {
        self.selected = i.filter(|i| *i < self.rows.len());
        if let Some(i) = self.selected {
            self.ensure_visible(i);
        }
    }

    /// Move the selection by `delta` rows, clamped to the ends.
    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.selected.unwrap_or(0) as isize;
        let n = (cur + delta).clamp(0, self.rows.len() as isize - 1);
        self.select(Some(n as usize));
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
            self.select(Some(i));
            cx.emit(Event::SelectionChanged(cx.id, i));
        }
        cx.repaint();
    }
}

impl Widget for List {
    fn measure(&mut self, cx: &mut Cx<'_>, _max_w: Option<f32>) -> (f32, f32) {
        self.row_h = cx.theme.metrics.control_h;
        (
            cx.theme.metrics.control_h * 8.0,
            self.row_h * self.visible_rows as f32,
        )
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
        let st_detail = st.clone().with_align(Align::Start);
        for i in first..last {
            let y0 = cx.bounds.y0 + i as f32 * self.row_h - self.offset;
            let rb = Bounds::new(cx.bounds.x0, y0, cx.bounds.x1, y0 + self.row_h);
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
                    cx.text.layout(&row.text, &st, None, s),
                    row.detail
                        .as_ref()
                        .map(|d| cx.text.layout(d, &st_detail, None, s)),
                )
            });
            let (tx, ty) = super::text_origin(rp, pad, &e.0, s);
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
        // ROT-GAP(ui-scrollbars): the list shows a passive position
        // indicator and scroll areas none; draggable scrollbars (and
        // keyboard paging in scroll areas) are missing.
        // Scroll position indicator (no interaction in this slice).
        let total = self.rows.len() as f32 * self.row_h;
        if total > self.view_h + 0.5 {
            let w = cx.line(cx.theme.metrics.scrollbar);
            let th =
                (self.view_h / total * cx.px.h() as f32).max(cx.theme.metrics.control_h / 2.0 * s);
            let ty = cx.px.y0 as f32 + self.offset / self.max_offset() * (cx.px.h() as f32 - th);
            let r = PxRect::new(
                cx.px.x1 - w,
                ty.round() as i32,
                cx.px.x1,
                (ty + th).round() as i32,
            );
            cx.painter.fill(r, look.muted);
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
