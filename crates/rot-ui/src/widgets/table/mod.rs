use super::{text_origin, within};
use crate::widget::{Change, Constraint, MeasureCx, Measured};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Display;
use std::ops::Range;

use rot_text::{Align, TextLayout, TextStyle};
use rot_theme::Rgba;

use super::Empty;
use super::faces::Faces;
use crate::edit::Step;
use crate::geom::{Bounds, PxRect, device_step, px, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::scrollbar::{self, Part, Thumb};
use crate::theme::{Edge, LookOverride, Tone};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, CellAccess, CursorShape, Cx, EditCmd, Event, HeaderAccess,
    Input, Key, KeyPress, PaintCx, Point, Request, Role, RowAccess, TableAccess, Widget,
};
use crate::widgets::menu::{Menu, MenuPanel};


mod column;
mod edit;
mod geometry;
mod input;
mod model;
mod paint;

pub use column::*;
pub use geometry::*;
pub use model::*;
use paint::*;

#[derive(Clone, Copy)]
enum Slot {
    Head(usize),
    Row(usize),
}

struct RowPress {
    row: usize,
    at: Point,
    count: u8,
    picked: bool,
}

const ROWS_PER_DETENT: f32 = 3.0;

const EDGE_SLOP: f32 = 3.0;

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Bar {
        vertical: bool,
        at: i32,
    },
    Resize {
        col: usize,
        start_x: f32,
        start_w: f32,
    },
    Move {
        col: usize,
        at: f32,
    },
}

const INDENT_ROWS: f32 = 0.75;

pub struct Table<M: TableModel> {
    model: M,
    columns: Vec<Column>,
    order: Vec<usize>,
    grouped: bool,
    heads: Vec<(usize, String)>,
    head_disp: Vec<usize>,
    reorderable: bool,
    drag_source: bool,
    press: Option<RowPress>,
    head_press_x: f32,
    drop_key: Option<u64>,
    sel: Selection,
    multi: bool,
    single_click: bool,
    sort: Option<(usize, SortDir)>,
    offset_y: f64,
    offset_x: f32,
    visible_rows: usize,
    header_override: Option<LookOverride>,
    hover_row: Option<usize>,
    hover_head: Option<usize>,
    hover_edge: bool,
    press_head: Option<usize>,
    grab: Option<Grab>,
    typed: String,
    cursor_hint: usize,
    row_h: f32,
    row_height: Option<f32>,
    geo: Geo,

    advance: Option<(u64, f32)>,

    auto_key: Option<(u64, usize)>,

    faces: Faces<4>,
    triangles: Triangles,
    vbar: Option<(PxRect, Thumb)>,
    hbar: Option<(PxRect, Thumb)>,
    context: Option<Menu>,
    editing: Option<CellEdit>,
    empty: Option<Empty>,
}

struct CellEdit {
    key: u64,
    col: usize,
    edit: crate::edit::TextEdit,
    original: String,
    layout: Option<TextLayout>,

    origin: (f32, f32),
}

impl<M: TableModel> Table<M> {
    pub fn new(columns: Vec<Column>, model: M) -> Table<M> {
        Table {
            model,
            order: (0..columns.len()).collect(),
            columns,
            grouped: false,
            heads: Vec::new(),
            head_disp: Vec::new(),
            reorderable: false,
            drag_source: false,
            press: None,
            head_press_x: 0.0,
            drop_key: None,
            sel: Selection::new(),
            multi: false,
            single_click: false,
            sort: None,
            offset_y: 0.0,
            offset_x: 0.0,
            visible_rows: 8,
            header_override: None,
            hover_row: None,
            hover_head: None,
            hover_edge: false,
            press_head: None,
            grab: None,
            typed: String::new(),
            cursor_hint: 0,
            row_h: 0.0,
            row_height: None,
            geo: Geo::default(),
            advance: None,
            auto_key: None,
            faces: Faces::default(),
            triangles: Triangles::default(),
            vbar: None,
            hbar: None,
            context: None,
            editing: None,
            empty: None,
        }
    }

    pub fn set_row_height(&mut self, height: Option<f32>) -> bool {
        if self.row_height == height {
            return false;
        }
        self.row_height = height;
        true
    }

    pub fn set_empty(&mut self, empty: Option<Empty>) -> bool {
        if self.empty == empty {
            return false;
        }
        self.empty = empty;
        true
    }

    pub fn with_context_menu(mut self, menu: Menu) -> Table<M> {
        self.context = Some(menu);
        self
    }

    pub fn context_menu_mut(&mut self) -> Option<&mut Menu> {
        self.context.as_mut()
    }

    fn open_context(&mut self, cx: &mut Cx<'_>, x: f32, y: f32, keyboard: bool) {
        let Some(menu) = &self.context else { return };
        let mut panel = MenuPanel::new(menu.with_accels(cx.shortcuts), false, false);
        if keyboard {
            panel = panel.select_first();
        }
        cx.open_popup(PopupSpec::at_point(x, y, WidgetPopup::boxed(panel)));
    }

    pub fn multi(mut self, yes: bool) -> Table<M> {
        self.multi = yes;
        self
    }

    pub fn reorderable(mut self, yes: bool) -> Table<M> {
        self.reorderable = yes;
        self
    }

    pub fn drag_source(mut self, yes: bool) -> Table<M> {
        self.drag_source = yes;
        self
    }

    pub fn set_grouped(&mut self, on: bool) -> bool {
        let changed = self.grouped != on;
        self.grouped = on;
        self.rebuild_heads();
        changed
    }

    pub fn set_drop_key(&mut self, key: Option<u64>) -> bool {
        std::mem::replace(&mut self.drop_key, key) != key
    }

    pub fn key_at(&self, x: f32, y: f32) -> Option<u64> {
        self.row_at(x, y).map(|r| self.model.key(r))
    }

    pub fn column_order(&self) -> &[usize] {
        &self.order
    }

    pub fn set_column_order(&mut self, wanted: &[usize]) -> bool {
        let n = self.columns.len();
        let mut order: Vec<usize> = Vec::with_capacity(n);
        for c in wanted {
            if *c < n && !order.contains(c) {
                order.push(*c);
            }
        }
        for c in 0..n {
            if !order.contains(&c) {
                order.push(c);
            }
        }
        std::mem::replace(&mut self.order, order) != self.order
    }

    fn move_column(&mut self, col: usize, x: f32) -> bool {
        let target = self
            .col_spans()
            .find(|(i, _, a, b)| *i != col && x < (a + b) / 2.0)
            .map(|(i, ..)| i);
        let Some(from) = self.order.iter().position(|c| *c == col) else {
            return false;
        };
        let before = self.order.clone();
        self.order.remove(from);
        let at = match target {
            Some(t) => self
                .order
                .iter()
                .position(|c| *c == t)
                .unwrap_or(self.order.len()),
            None => self
                .order
                .iter()
                .rposition(|c| self.columns.get(*c).is_some_and(|c| c.visible))
                .map_or(self.order.len(), |p| p + 1),
        };
        self.order.insert(at, col);
        before != self.order
    }

    fn drop_x(&self, col: usize, x: f32) -> f32 {
        let mut end = self.geo.body.x0 - self.offset_x;
        for (i, _, a, b) in self.col_spans() {
            end = b;
            if i != col && x < (a + b) / 2.0 {
                return a;
            }
        }
        end
    }

    fn rebuild_heads(&mut self) {
        self.heads.clear();
        self.head_disp.clear();
        if !self.grouped {
            return;
        }
        let mut last: Option<String> = None;
        for r in 0..self.model.len() {
            let g = self.model.group(r).map(Cow::into_owned);
            if g.is_some() && g != last {
                self.head_disp.push(r + self.heads.len());
                self.heads.push((r, g.clone().unwrap_or_default()));
            }
            last = g;
        }
    }

    fn dlen(&self) -> usize {
        self.model.len() + self.heads.len()
    }

    fn disp_of(&self, row: usize) -> usize {
        row + self.heads.partition_point(|h| h.0 <= row)
    }

    fn slot(&self, d: usize) -> Slot {
        match self.head_disp.binary_search(&d) {
            Ok(k) => Slot::Head(k),
            Err(k) => Slot::Row(d - k),
        }
    }

    pub fn single_click(mut self, yes: bool) -> Table<M> {
        self.single_click = yes;
        self
    }

    pub fn visible_rows(mut self, n: usize) -> Table<M> {
        self.visible_rows = n.max(1);
        self
    }

    pub fn header_look(mut self, o: LookOverride) -> Table<M> {
        self.header_override = Some(o);
        self
    }

    pub fn with_sort(mut self, column: usize, dir: SortDir) -> Table<M> {
        self.sort = Some((column, dir));
        self
    }

    pub fn model(&self) -> &M {
        &self.model
    }

    pub fn model_mut(&mut self) -> &mut M {
        &mut self.model
    }

    pub fn update(&mut self, f: impl FnOnce(&mut M)) -> Change {
        f(&mut self.model);
        self.refresh();
        Change::Layout
    }

    pub fn refresh(&mut self) -> bool {
        self.reconcile(None)
    }

    fn reconcile(&mut self, fallback: Option<u64>) -> bool {
        self.rebuild_heads();
        let before = self.sel.len();
        let model = &self.model;
        self.sel.retain(|k| model.row_of_key(k).is_some());
        let fallback = fallback.filter(|k| self.model.row_of_key(*k).is_some());
        if self.sel.is_empty()
            && before > 0
            && let Some(k) = fallback
        {
            self.sel.set_single(k);
        }
        let n = self.model.len();
        match self.sel.cursor.and_then(|k| self.model.row_of_key(k)) {
            Some(r) => self.cursor_hint = r,
            None if n == 0 => self.sel.forget_cursor(),
            None => {
                let k = fallback.unwrap_or_else(|| self.model.key(self.cursor_hint.min(n - 1)));
                self.cursor_hint = self.model.row_of_key(k).unwrap_or(0);
                self.sel.cursor = Some(k);
                if self.sel.anchor.is_none() {
                    self.sel.anchor = Some(k);
                }
            }
        }
        self.hover_row = None;
        self.offset_y = self.offset_y.clamp(0.0, self.max_y());
        self.sel.len() != before
    }

    pub fn rows_changed(&self, range: Range<usize>) -> Option<Bounds> {
        let vis = self.window();
        if range.is_empty() {
            return None;
        }
        let (a, b) = (
            self.disp_of(range.start).max(vis.start),
            (self.disp_of(range.end - 1) + 1).min(vis.end),
        );
        if a >= b {
            return None;
        }
        let (r0, r1) = (self.disp_bounds(a)?, self.disp_bounds(b - 1)?);
        Some(Bounds::new(r0.x0, r0.y0, r0.x1, r1.y1))
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub fn set_column_width(&mut self, column: usize, w: f32) -> bool {
        let Some(c) = self.columns.get_mut(column) else {
            return false;
        };
        let w = w.clamp(c.min_w, c.max_w.max(c.min_w));
        let changed = c.width != w;
        c.width = w;
        c.user_sized = true;
        changed
    }

    pub fn set_column_visible(&mut self, column: usize, visible: bool) -> bool {
        let others = self
            .columns
            .iter()
            .enumerate()
            .filter(|(i, c)| *i != column && c.visible)
            .count();
        if let Some(c) = self.columns.get_mut(column)
            && (visible || others > 0)
            && c.visible != visible
        {
            c.visible = visible;
            return true;
        }
        false
    }

    pub fn sort(&self) -> Option<(usize, SortDir)> {
        self.sort
    }

    pub fn set_sort(&mut self, s: Option<(usize, SortDir)>) -> bool {
        let changed = self.sort != s;
        self.sort = s;
        changed
    }

    pub fn selection(&self) -> &Selection {
        &self.sel
    }

    pub fn selected_keys(&self) -> Vec<u64> {
        let mut v: Vec<(usize, u64)> = self
            .sel
            .keys()
            .filter_map(|k| self.model.row_of_key(k).map(|r| (r, k)))
            .collect();
        v.sort_unstable();
        v.into_iter().map(|(_, k)| k).collect()
    }

    pub fn cursor_key(&self) -> Option<u64> {
        self.sel.cursor()
    }

    pub fn cursor_row(&self) -> Option<usize> {
        self.sel.cursor().and_then(|k| self.model.row_of_key(k))
    }

    pub fn select_keys(&mut self, keys: &[u64]) -> bool {
        let before = (self.sel.keys.clone(), self.sel.cursor, self.sel.anchor);
        self.sel.clear();
        for k in keys {
            if self.model.row_of_key(*k).is_some() {
                self.sel.keys.insert(*k);
                self.sel.cursor = Some(*k);
                self.sel.anchor.get_or_insert(*k);
            }
        }
        if let Some(r) = self.cursor_row() {
            self.cursor_hint = r;
        }
        before != (self.sel.keys.clone(), self.sel.cursor, self.sel.anchor)
    }

    pub fn select_row(&mut self, row: usize) -> bool {
        if row >= self.model.len() {
            return false;
        }
        let sel = self.sel.set_single(self.model.key(row));
        self.cursor_hint = row;
        self.ensure_visible(row) | sel
    }

    pub fn clear_selection(&mut self) -> bool {
        self.sel.clear()
    }

    pub fn scroll_to_row(&mut self, row: usize) -> bool {
        self.ensure_visible(row.min(self.model.len().saturating_sub(1)))
    }

    pub fn scroll_y(&self) -> f64 {
        self.offset_y
    }

    pub fn set_scroll_y(&mut self, y: f64) -> bool {
        let y = y.clamp(0.0, self.max_y().max(0.0));
        std::mem::replace(&mut self.offset_y, y) != y
    }

    pub fn visible_window(&self) -> Range<usize> {
        let w = self.window();
        let rows = |d: usize| match self.slot(d) {
            Slot::Row(r) => r,
            Slot::Head(k) => self.heads.get(k).map_or(0, |h| h.0),
        };
        if w.is_empty() {
            return 0..0;
        }
        rows(w.start)..(rows(w.end - 1) + 1).min(self.model.len())
    }
}

impl<M: TableModel> Widget for Table<M> {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        self.row_h = device_step(self.row_height.unwrap_or(m.control_h), cx.scale);
        let avail = c.width.limit().unwrap_or(m.table_w);
        let look = cx.look(&cx.theme.list);
        self.resolve_widths(cx, &look, avail);
        Measured::from((
            self.content_w().min(m.table_w),
            self.row_height.unwrap_or(m.control_h) * (self.visible_rows as f32 + 1.0),
        ))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.paint_table(cx);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        self.handle_input(cx, ev)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn cursor(&self) -> CursorShape {
        if self.hover_edge || matches!(self.grab, Some(Grab::Resize { .. })) {
            CursorShape::ResizeCol
        } else {
            CursorShape::Default
        }
    }

    fn access(&self) -> Access {
        let header: Vec<HeaderAccess> = self
            .col_spans()
            .map(|(ci, col, x0, x1)| HeaderAccess {
                column: ci,
                title: col.title.clone(),
                sort: self.sort.filter(|(c, _)| *c == ci).map(|(_, d)| d),
                bounds: Bounds::new(x0, self.geo.header.y0, x1, self.geo.header.y1),
            })
            .collect();
        let tree = self.model.is_tree();
        let body = if self.row_h > 0.0 {
            self.window()
                .filter_map(|d| match self.slot(d) {
                    Slot::Row(i) => Some((d, i)),
                    Slot::Head(_) => None,
                })
                .map(|(d, i)| {
                    let (top, bot) = (self.row_edge(d), self.row_edge(d + 1));
                    RowAccess {
                        index: i,
                        selected: self.sel.contains(self.model.key(i)),
                        level: tree.then(|| self.model.depth(i) + 1),
                        expanded: self.model.expanded(i),
                        bounds: Bounds::new(self.geo.body.x0, top, self.geo.body.x1, bot),
                        cells: self
                            .col_spans()
                            .map(|(ci, _, x0, x1)| CellAccess {
                                column: ci,
                                text: self.model.cell(i, ci).text.into_owned(),
                                bounds: Bounds::new(x0, top, x1, bot),
                            })
                            .collect(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        Access {
            role: Role::Table,
            table: Some(Box::new(TableAccess {
                rows: self.model.len(),
                columns: self.col_spans().count(),
                header,
                body,
            })),
            ..Access::default()
        }
    }
}
