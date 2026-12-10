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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggled(self) -> SortDir {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }
}

pub fn next_sort(current: Option<(usize, SortDir)>, column: usize) -> (usize, SortDir) {
    match current {
        Some((c, d)) if c == column => (c, d.toggled()),
        _ => (column, SortDir::Asc),
    }
}

pub fn resize_width(start: f32, delta: f32, min: f32, max: f32) -> f32 {
    (start + delta).clamp(min, max.max(min))
}

pub fn visible_rows(offset: f64, view_h: f32, row_h: f32, n: usize) -> Range<usize> {
    if n == 0 || row_h <= 0.0 || view_h <= 0.0 {
        return 0..0;
    }
    let rh = f64::from(row_h);
    let o = offset.max(0.0);
    let first = ((o / rh).floor() as usize).min(n - 1);
    let last = (((o + f64::from(view_h)) / rh).ceil() as usize).min(n);
    first..last.max(first + 1)
}

pub fn max_row_offset(n: usize, row_h: f32, view_h: f32) -> f64 {
    (n as f64 * f64::from(row_h) - f64::from(view_h)).max(0.0)
}

pub fn offset_for_row(offset: f64, row: usize, row_h: f32, view_h: f32, n: usize) -> f64 {
    let y0 = row as f64 * f64::from(row_h);
    let y1 = y0 + f64::from(row_h);
    let o = if y0 < offset {
        y0
    } else if y1 > offset + f64::from(view_h) {
        y1 - f64::from(view_h)
    } else {
        offset
    };
    o.clamp(0.0, max_row_offset(n, row_h, view_h))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Geo {
    pub header: Bounds,

    pub body: Bounds,
    pub vstrip: Option<Bounds>,
    pub hstrip: Option<Bounds>,
}

pub(crate) fn geometry(
    bounds: Bounds,
    header_h: f32,
    content_w: f32,
    content_h: f64,
    bar: f32,
    overlay: bool,
) -> Geo {
    let top = (bounds.y0 + header_h).min(bounds.y1);
    let reserve = if overlay { 0.0 } else { bar };
    let h0 = bounds.y1 - top;
    let mut v = content_h > f64::from(h0) + 0.5;
    let h = content_w > bounds.w() - if v { reserve } else { 0.0 } + 0.5;
    if h && !v {
        v = content_h > f64::from(h0 - reserve) + 0.5;
    }
    let body = Bounds::new(
        bounds.x0,
        top,
        bounds.x1 - if v { reserve } else { 0.0 },
        bounds.y1 - if h { reserve } else { 0.0 },
    );
    Geo {
        header: Bounds::new(bounds.x0, bounds.y0, bounds.x1, top),
        body,
        vstrip: v.then(|| {
            Bounds::new(
                bounds.x1 - bar,
                top,
                bounds.x1,
                bounds.y1 - if h { bar } else { 0.0 },
            )
        }),
        hstrip: h.then(|| {
            Bounds::new(
                bounds.x0,
                bounds.y1 - bar,
                bounds.x1 - if v { bar } else { 0.0 },
                bounds.y1,
            )
        }),
    }
}

#[derive(Clone, Debug, Default)]
pub struct Selection {
    keys: HashSet<u64>,
    anchor: Option<u64>,
    cursor: Option<u64>,
}

impl Selection {
    pub fn new() -> Selection {
        Selection::default()
    }
    pub fn contains(&self, key: u64) -> bool {
        self.keys.contains(&key)
    }
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn keys(&self) -> impl Iterator<Item = u64> + '_ {
        self.keys.iter().copied()
    }
    pub fn anchor(&self) -> Option<u64> {
        self.anchor
    }
    pub fn cursor(&self) -> Option<u64> {
        self.cursor
    }
    pub fn clear(&mut self) -> bool {
        let had = !self.keys.is_empty();
        self.keys.clear();
        had
    }
    pub fn set_single(&mut self, key: u64) -> bool {
        let same = self.keys.len() == 1
            && self.keys.contains(&key)
            && self.anchor == Some(key)
            && self.cursor == Some(key);
        if same {
            return false;
        }
        self.keys.clear();
        self.keys.insert(key);
        self.anchor = Some(key);
        self.cursor = Some(key);
        true
    }
    pub fn toggle(&mut self, key: u64) -> bool {
        if !self.keys.remove(&key) {
            self.keys.insert(key);
        }
        self.anchor = Some(key);
        self.cursor = Some(key);
        true
    }
    pub fn set_cursor(&mut self, key: u64) -> bool {
        self.cursor.replace(key) != Some(key)
    }

    pub fn select_range(
        &mut self,
        key_of: &dyn Fn(usize) -> u64,
        a: usize,
        b: usize,
        additive: bool,
    ) {
        if !additive {
            self.keys.clear();
        }
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.keys.extend((lo..=hi).map(key_of));
        self.cursor = Some(key_of(b));
        if self.anchor.is_none() {
            self.anchor = Some(key_of(a));
        }
    }

    pub fn select_all(&mut self, n: usize, key_of: &dyn Fn(usize) -> u64) {
        self.keys = (0..n).map(key_of).collect();
        if n > 0 {
            self.anchor.get_or_insert_with(|| key_of(0));
            self.cursor.get_or_insert_with(|| key_of(0));
        }
    }

    pub fn retain(&mut self, mut f: impl FnMut(u64) -> bool) {
        self.keys.retain(|k| f(*k));
        if self.anchor.is_some_and(|k| !f(k)) {
            self.anchor = self.cursor;
        }
    }
    pub(crate) fn forget_cursor(&mut self) {
        self.cursor = None;
        self.anchor = None;
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell<'a> {
    pub text: Cow<'a, str>,

    pub tone: Tone,
    pub bold: bool,
    pub marks: Vec<std::ops::Range<usize>>,
}

impl<'a> Cell<'a> {
    pub fn text(t: impl Into<Cow<'a, str>>) -> Cell<'a> {
        Cell {
            text: t.into(),
            ..Cell::default()
        }
    }

    pub fn number(n: impl Display) -> Cell<'static> {
        Cell::text(n.to_string())
    }
    pub fn tone(mut self, t: Tone) -> Cell<'a> {
        self.tone = t;
        self
    }

    pub fn muted(self) -> Cell<'a> {
        self.tone(Tone::Muted)
    }
    pub fn bold(mut self, b: bool) -> Cell<'a> {
        self.bold = b;
        self
    }
    pub fn marks(mut self, marks: Vec<std::ops::Range<usize>>) -> Cell<'a> {
        self.marks = marks;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expand {
    Unchanged,

    Changed,

    NeedsChildren,
}

pub trait TableModel: 'static {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn key(&self, row: usize) -> u64;
    fn cell(&self, row: usize, column: usize) -> Cell<'_>;

    fn row_of_key(&self, key: u64) -> Option<usize> {
        (0..self.len()).find(|r| self.key(*r) == key)
    }

    fn is_tree(&self) -> bool {
        false
    }
    fn depth(&self, _row: usize) -> usize {
        0
    }

    fn expanded(&self, _row: usize) -> Option<bool> {
        None
    }
    fn set_expanded(&mut self, _row: usize, _expanded: bool) -> Expand {
        Expand::Unchanged
    }
    fn parent_row(&self, _row: usize) -> Option<usize> {
        None
    }

    fn group(&self, _row: usize) -> Option<Cow<'_, str>> {
        None
    }

    fn icon(&self, _row: usize) -> Option<Cow<'_, str>> {
        None
    }

    fn thumbnail(&self, _row: usize) -> Option<crate::Image> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnWidth {
    Chars(f32),

    Fr(f32),

    Auto,
}

const AUTO_ROWS: usize = 64;

const ADVANCE_SAMPLE: &str = "etaoinshrdlucmfwypvbgkjqxz0123456789 ";

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub title: String,
    pub align: Align,

    pub spec: Option<ColumnWidth>,

    pub min_chars: Option<f32>,
    pub width: f32,
    pub min_w: f32,
    pub max_w: f32,

    pub user_sized: bool,
    pub resizable: bool,
    pub sortable: bool,

    pub numeric: bool,
    pub visible: bool,

    pub editable: bool,

    pub edit_stem: bool,
}

impl Column {
    pub fn new(title: impl Into<String>) -> Column {
        Column {
            title: title.into(),
            align: Align::Start,
            spec: None,
            min_chars: None,
            width: 0.0,
            min_w: 0.0,
            max_w: f32::INFINITY,
            user_sized: false,
            resizable: true,
            sortable: false,
            numeric: false,
            visible: true,
            editable: false,
            edit_stem: false,
        }
    }
    pub fn width(mut self, w: ColumnWidth) -> Column {
        self.spec = Some(w);
        self
    }

    pub fn chars(self, n: f32) -> Column {
        self.width(ColumnWidth::Chars(n))
    }

    pub fn min_chars(mut self, n: f32) -> Column {
        self.min_chars = Some(n);
        self
    }
    pub fn align(mut self, a: Align) -> Column {
        self.align = a;
        self
    }

    pub fn numeric(mut self, n: bool) -> Column {
        self.numeric = n;
        self.align = if n { Align::End } else { Align::Start };
        self
    }
    pub fn sortable(mut self, s: bool) -> Column {
        self.sortable = s;
        self
    }
    pub fn resizable(mut self, r: bool) -> Column {
        self.resizable = r;
        self
    }
    pub fn visible(mut self, v: bool) -> Column {
        self.visible = v;
        self
    }

    pub fn editable(mut self, e: bool, stem: bool) -> Column {
        self.editable = e;
        self.edit_stem = stem;
        self
    }
}

fn spans<'a>(
    columns: &'a [Column],
    order: &'a [usize],
    mut x: f32,
) -> impl Iterator<Item = (usize, &'a Column, f32, f32)> + 'a {
    order
        .iter()
        .filter_map(|i| columns.get(*i).map(|c| (*i, c)))
        .filter(|(_, c)| c.visible)
        .map(move |(i, c)| {
            let x0 = x;
            x += c.width;
            (i, c, x0, x)
        })
}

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

fn aligned_x(rect: PxRect, pad: i32, width_px: i32, align: Align) -> i32 {
    match align {
        Align::Start => rect.x0 + pad,
        Align::End => rect.x1 - pad - width_px,
        Align::Center => rect.x0 + (rect.w() - width_px) / 2,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tri {
    Up,
    Down,
    Right,
}

#[derive(Default)]
struct Triangles {
    paths: Vec<(Tri, i32, i32, tiny_skia::Path)>,
}

impl Triangles {
    const KEEP: usize = 8;

    fn draw(&mut self, p: &mut crate::Painter<'_>, area: PxRect, dir: Tri, c: Rgba) {
        let (w, h) = (area.w(), area.h());
        let at = match self
            .paths
            .iter()
            .position(|e| e.0 == dir && e.1 == w && e.2 == h)
        {
            Some(at) => at,
            None => {
                let Some(path) = triangle_path(dir, w as f32, h as f32) else {
                    return;
                };
                if self.paths.len() >= Self::KEEP {
                    self.paths.clear();
                }
                self.paths.push((dir, w, h, path));
                self.paths.len() - 1
            }
        };
        if let Some(e) = self.paths.get(at) {
            p.path(area, &e.3, c, None);
        }
    }
}

fn triangle_path(dir: Tri, w: f32, h: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    match dir {
        Tri::Up => {
            pb.move_to(0.0, h);
            pb.line_to(w, h);
            pb.line_to(w / 2.0, 0.0);
        }
        Tri::Down => {
            pb.move_to(0.0, 0.0);
            pb.line_to(w, 0.0);
            pb.line_to(w / 2.0, h);
        }
        Tri::Right => {
            pb.move_to(0.0, 0.0);
            pb.line_to(w, h / 2.0);
            pb.line_to(0.0, h);
        }
    }
    pb.close();
    pb.finish()
}

fn edge_frame(p: &mut crate::Painter<'_>, look: &crate::Look, r: PxRect, bw: i32, pressed: bool) {
    match look.edge {
        Edge::Flat => {}
        Edge::Border => p.frame(r, bw, look.border),
        Edge::Raised => p.bevel(r, bw, !pressed, look.bevel_light, look.bevel_dark),
        Edge::Sunken => p.bevel(r, bw, false, look.bevel_light, look.bevel_dark),
    }
}

fn face_index(numeric: bool, bold: bool) -> usize {
    usize::from(numeric) | usize::from(bold) << 1
}

fn tri_px(row_h: f32, scale: f32) -> i32 {
    px(row_h * 0.3, scale).max(3) | 1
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

    fn content_w(&self) -> f32 {
        self.columns
            .iter()
            .filter(|c| c.visible)
            .map(|c| c.width)
            .sum()
    }

    fn content_h(&self) -> f64 {
        self.dlen() as f64 * f64::from(self.row_h)
    }

    fn view_h(&self) -> f32 {
        self.geo.body.h()
    }

    fn max_y(&self) -> f64 {
        max_row_offset(self.dlen(), self.row_h, self.view_h())
    }

    fn max_x(&self) -> f32 {
        (self.content_w() - self.geo.body.w()).max(0.0)
    }

    fn sync(&mut self, bounds: Bounds, theme: &crate::Theme, scale: f32, overlay: bool) {
        self.row_h = device_step(self.row_height.unwrap_or(theme.metrics.control_h), scale);
        let bar = theme.metrics.scrollbar;
        let probe = geometry(
            bounds,
            theme.metrics.control_h,
            self.content_w(),
            self.content_h(),
            bar,
            overlay,
        );
        let room = bounds.w()
            - if probe.vstrip.is_some() && !overlay {
                bar
            } else {
                0.0
            };
        self.share_remaining(room);
        self.geo = geometry(
            bounds,
            theme.metrics.control_h,
            self.content_w(),
            self.content_h(),
            bar,
            overlay,
        );
        self.offset_y = self.offset_y.clamp(0.0, self.max_y());
        self.offset_x = self.offset_x.clamp(0.0, self.max_x());
    }

    fn char_advance(&mut self, cx: &mut MeasureCx<'_>, style: &TextStyle) -> f32 {
        let key = style.key();
        if let Some((k, a)) = self.advance
            && k == key
        {
            return a;
        }
        let n = ADVANCE_SAMPLE.chars().count().max(1) as f32;
        let a = cx
            .text
            .layout(ADVANCE_SAMPLE, style, None, cx.scale)
            .width()
            / n;
        self.advance = Some((key, a));
        a
    }

    fn resolve_widths(&mut self, cx: &mut MeasureCx<'_>, look: &crate::Look, avail: f32) {
        let m = cx.theme.metrics;
        let style = cx.theme.text_style(look).clone();
        let adv = self.char_advance(cx, &style);
        let key = (style.key(), self.model.len());
        let auto_stale = self.auto_key != Some(key);
        self.auto_key = Some(key);
        let pad = 2.0 * look.pad_x + m.mark;
        for i in 0..self.columns.len() {
            let Some(c) = self.columns.get(i) else { break };
            let min_w = c.min_chars.map_or(m.column_min_w, |n| n * adv);
            let sized = c.user_sized;
            let auto = !sized && c.spec == Some(ColumnWidth::Auto);
            let w = match (sized, c.spec) {
                (true, _) | (_, Some(ColumnWidth::Fr(_))) => c.width,
                (false, Some(ColumnWidth::Chars(n))) => n * adv,
                (false, Some(ColumnWidth::Auto)) => c.width,
                (false, None) => m.column_w,
            };
            let content = (auto && (auto_stale || c.width <= 0.0))
                .then(|| self.auto_content(cx, &style, i, pad));
            if let Some(c) = self.columns.get_mut(i) {
                c.min_w = min_w;
                c.width = content.unwrap_or(w).clamp(min_w, c.max_w.max(min_w));
            }
        }
        self.share_remaining(avail);
    }

    fn auto_content(&self, cx: &mut MeasureCx<'_>, style: &TextStyle, col: usize, pad: f32) -> f32 {
        let title = self.columns.get(col).map_or("", |c| c.title.as_str());
        let mut w = cx.text.layout_cached(title, style, None, cx.scale).width();
        for row in 0..self.model.len().min(AUTO_ROWS) {
            let cell = self.model.cell(row, col);
            w = w.max(
                cx.text
                    .layout_cached(&cell.text, style, None, cx.scale)
                    .width(),
            );
        }
        w + pad
    }

    fn share_remaining(&mut self, avail: f32) {
        let fr = |c: &Column| match c.spec {
            Some(ColumnWidth::Fr(w)) if !c.user_sized && c.visible => Some(w.max(0.0)),
            _ => None,
        };
        let total: f32 = self.columns.iter().filter_map(fr).sum();
        if total <= 0.0 {
            return;
        }
        let taken: f32 = self
            .columns
            .iter()
            .filter(|c| c.visible && fr(c).is_none())
            .map(|c| c.width)
            .sum();
        let left = (avail - taken).max(0.0);
        for c in &mut self.columns {
            if let Some(w) = fr(c) {
                c.width = (left * w / total).clamp(c.min_w, c.max_w.max(c.min_w));
            }
        }
    }

    fn window(&self) -> Range<usize> {
        visible_rows(self.offset_y, self.view_h(), self.row_h, self.dlen())
    }

    fn row_edge(&self, row: usize) -> f32 {
        let first = (self.offset_y / f64::from(self.row_h)).floor().max(0.0) as usize;
        let frac = (self.offset_y - first as f64 * f64::from(self.row_h)) as f32;
        self.geo.body.y0 - frac + (row as f32 - first as f32) * self.row_h
    }

    fn row_bounds(&self, row: usize) -> Option<Bounds> {
        self.disp_bounds(self.disp_of(row))
    }

    fn disp_bounds(&self, row: usize) -> Option<Bounds> {
        let w = self.window();
        if row < w.start || row >= w.end {
            return None;
        }
        let (y0, y1) = (self.row_edge(row), self.row_edge(row + 1));
        let b = &self.geo.body;
        Some(Bounds::new(b.x0, y0.max(b.y0), b.x1, y1.min(b.y1)))
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let b = &self.geo.body;
        if self.row_h <= 0.0 || !b.contains(x, y) {
            return None;
        }
        let r = ((f64::from(y - b.y0) + self.offset_y) / f64::from(self.row_h)).floor();
        if r < 0.0 || (r as usize) >= self.dlen() {
            return None;
        }
        match self.slot(r as usize) {
            Slot::Row(row) => Some(row),
            Slot::Head(_) => None,
        }
    }

    fn ensure_visible(&mut self, row: usize) -> bool {
        if self.row_h <= 0.0 {
            return false;
        }
        let y = offset_for_row(
            self.offset_y,
            self.disp_of(row),
            self.row_h,
            self.view_h(),
            self.dlen(),
        );
        std::mem::replace(&mut self.offset_y, y) != y
    }

    fn col_spans(&self) -> impl Iterator<Item = (usize, &Column, f32, f32)> + '_ {
        spans(&self.columns, &self.order, self.geo.body.x0 - self.offset_x)
    }

    fn col_at(&self, x: f32) -> Option<usize> {
        if x >= self.geo.body.x1 {
            return None;
        }
        self.col_spans()
            .find(|(_, _, a, b)| x >= *a && x < *b)
            .map(|(i, ..)| i)
    }

    fn in_header(&self, y: f32) -> bool {
        y >= self.geo.header.y0 && y < self.geo.header.y1
    }

    fn edge_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.in_header(y) || x < self.geo.header.x0 || x >= self.geo.body.x1 + EDGE_SLOP {
            return None;
        }
        self.col_spans()
            .filter(|(_, c, ..)| c.resizable)
            .find(|(.., b)| (x - b).abs() <= EDGE_SLOP)
            .map(|(i, ..)| i)
    }

    fn type_column(&self) -> usize {
        self.sort
            .map(|(c, _)| c)
            .filter(|c| self.columns.get(*c).is_some_and(|c| c.visible))
            .or_else(|| self.first_visible_col())
            .unwrap_or(0)
    }

    fn first_visible_col(&self) -> Option<usize> {
        self.order
            .iter()
            .copied()
            .find(|i| self.columns.get(*i).is_some_and(|c| c.visible))
    }

    fn indent(&self) -> f32 {
        self.row_h * INDENT_ROWS
    }

    fn anchor_row(&self) -> usize {
        self.sel
            .anchor()
            .and_then(|k| self.model.row_of_key(k))
            .or_else(|| self.cursor_row())
            .unwrap_or(0)
    }

    fn damage_rows(&self, cx: &mut Cx<'_>, rows: &[Option<usize>]) {
        for r in rows.iter().flatten() {
            if let Some(b) = self.row_bounds(*r) {
                cx.repaint_rect(b);
            }
        }
    }

    fn pick(&mut self, cx: &mut Cx<'_>, row: usize, ctrl: bool, shift: bool, move_only: bool) {
        let n = self.model.len();
        if n == 0 {
            return;
        }
        let row = row.min(n - 1);
        let old_cursor = self.cursor_row();
        let old_len = self.sel.len();
        let old_single = (old_len == 1)
            .then(|| self.sel.keys().next())
            .flatten()
            .and_then(|k| self.model.row_of_key(k));
        let key = self.model.key(row);
        let (range, changed);
        if self.multi && shift {
            let a = self.anchor_row();
            let model = &self.model;
            self.sel.select_range(&|r| model.key(r), a, row, ctrl);
            (range, changed) = (true, true);
        } else if self.multi && ctrl && move_only {
            self.sel.set_cursor(key);
            (range, changed) = (false, false);
        } else if self.multi && ctrl {
            self.sel.toggle(key);
            (range, changed) = (false, true);
        } else {
            let same = old_len == 1 && self.sel.contains(key);
            self.sel.set_single(key);
            (range, changed) = (false, !same);
        }
        self.cursor_hint = row;
        self.ensure_visible(row);
        if !range && (old_len <= 1 || (self.multi && ctrl)) {
            self.damage_rows(cx, &[old_cursor, old_single, Some(row)]);
        } else {
            cx.repaint();
        }
        if changed {
            cx.emit(Event::RowSelected(cx.id, Some(self.model.key(row))));
        }
    }

    fn toggle_node(&mut self, cx: &mut Cx<'_>, row: usize, want: bool) {
        let key = self.model.key(row);
        let e = self.model.set_expanded(row, want);
        if e == Expand::Unchanged {
            return;
        }
        if self.reconcile(Some(key)) {
            let key = self.cursor_row().map(|r| self.model.key(r));
            cx.emit(Event::RowSelected(cx.id, key));
        }
        if e == Expand::NeedsChildren {
            cx.emit(Event::TreeExpandRequested(cx.id, key));
        }
        cx.repaint();
    }

    fn context_at_row(&mut self, cx: &mut Cx<'_>, row: usize, x: f32, y: f32) {
        let key = self.model.key(row);
        if !self.sel.contains(key) {
            self.pick(cx, row, false, false, false);
        }
        cx.emit(Event::RowContext(cx.id, Some(key), Point::new(x, y)));
        self.open_context(cx, x, y, false);
    }

    fn type_ahead(&mut self, text: &str) -> Option<usize> {
        let n = self.model.len();
        if n == 0 {
            return None;
        }
        self.typed.push_str(&text.to_lowercase());
        let col = self.type_column();
        let cur = self.cursor_row().unwrap_or(0);

        let start = if self.typed.chars().count() == 1 {
            cur + 1
        } else {
            cur
        };
        (0..n).map(|i| (start + i) % n).find(|r| {
            self.model
                .cell(*r, col)
                .text
                .to_lowercase()
                .starts_with(&self.typed)
        })
    }

    fn scroll_by(&mut self, dx: f32, dy: f64) -> bool {
        let (ox, oy) = (self.offset_x, self.offset_y);
        self.offset_x = (self.offset_x + dx).clamp(0.0, self.max_x());
        self.offset_y = (self.offset_y + dy).clamp(0.0, self.max_y());
        (ox, oy) != (self.offset_x, self.offset_y)
    }

    pub fn begin_edit(&mut self, key: u64, column: usize) -> bool {
        let Some(row) = self.model.row_of_key(key) else {
            return false;
        };
        let Some(c) = self.columns.get(column).filter(|c| c.visible && c.editable) else {
            return false;
        };
        let text = self.model.cell(row, column).text.into_owned();
        let mut edit = crate::edit::TextEdit::new(text.clone());
        match text.rfind('.').filter(|i| c.edit_stem && *i > 0) {
            Some(i) => edit.select(0..i),
            None => edit.select_all(),
        }
        self.editing = Some(CellEdit {
            key,
            col: column,
            edit,
            original: text,
            layout: None,
            origin: (0.0, 0.0),
        });
        self.ensure_visible(row);
        true
    }

    pub fn editing(&self) -> Option<(u64, usize)> {
        self.editing.as_ref().map(|e| (e.key, e.col))
    }

    fn end_edit(&mut self, cx: &mut Cx<'_>, commit: bool) {
        let Some(e) = self.editing.take() else { return };
        if commit && e.edit.text() != e.original {
            cx.emit(Event::CellEdited(
                cx.id,
                e.key,
                e.col,
                e.edit.text().to_string(),
            ));
        }
        cx.repaint();
    }

    fn edit_input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> Option<bool> {
        let (key, col) = self.editing()?;
        let cell = self
            .model
            .row_of_key(key)
            .and_then(|r| self.cell_bounds(r, col));
        let e = self.editing.as_mut()?;
        let changed = |e: &mut CellEdit| e.layout = None;
        match ev {
            Input::Key(k) => {
                if let Some(c) = cx.edit_command(k) {
                    match c {
                        EditCmd::Copy | EditCmd::Cut if e.edit.has_selection() => {
                            cx.request(Request::SetClipboard(
                                e.edit.selected_text().to_string().into(),
                            ));
                            if c == EditCmd::Cut {
                                e.edit.cut();
                            }
                        }
                        EditCmd::Copy | EditCmd::Cut => {}
                        EditCmd::Paste => cx.request(Request::Paste {
                            target: cx.id,
                            primary: false,
                        }),
                        EditCmd::SelectAll => e.edit.select_all(),
                        EditCmd::Undo => {
                            e.edit.undo();
                        }
                        EditCmd::Redo => {
                            e.edit.redo();
                        }
                    }
                    changed(e);
                    cx.repaint();
                    return Some(true);
                }
                let m = k.mods;
                let ext = m.shift;
                match k.key {
                    Key::Enter => self.end_edit(cx, true),
                    Key::Escape => self.end_edit(cx, false),
                    Key::Tab => return Some(false),
                    Key::Left if m.ctrl => e.edit.step(Step::PrevWord, ext),
                    Key::Right if m.ctrl => e.edit.step(Step::NextWord, ext),
                    Key::Left => e.edit.step(Step::PrevGrapheme, ext),
                    Key::Right => e.edit.step(Step::NextGrapheme, ext),
                    Key::Home => e.edit.step(Step::Start, ext),
                    Key::End => e.edit.step(Step::End, ext),
                    Key::Backspace => {
                        e.edit.backspace(m.ctrl);
                    }
                    Key::Delete => {
                        e.edit.delete(m.ctrl);
                    }
                    _ => {
                        if let Some(t) = k.text.as_deref().filter(|t| {
                            !m.ctrl && !m.alt && !t.is_empty() && !t.chars().any(char::is_control)
                        }) {
                            e.edit.insert(t);
                        }
                    }
                }
                if let Some(e) = self.editing.as_mut() {
                    changed(e);
                }
                cx.repaint();
                Some(true)
            }
            Input::Paste(t) => {
                let clean: String = t.chars().filter(|c| !c.is_control()).collect();
                e.edit.paste(&clean);
                changed(e);
                cx.repaint();
                Some(true)
            }
            Input::Press { x, y, .. } => {
                let inside = cell.is_some_and(|b| b.contains(*x, *y));
                if inside {
                    if let Some(l) = &e.layout {
                        let i = l.hit(x - e.origin.0, y - e.origin.1);
                        e.edit.set_caret(i, cx.mods.shift);
                    }
                    cx.repaint();
                    return Some(true);
                }

                self.end_edit(cx, true);
                None
            }
            Input::Scroll { .. } | Input::FocusOut => {
                self.end_edit(cx, true);
                None
            }
            Input::Release { .. } | Input::PointerMove { .. } => {
                let inside = cell.is_some_and(
                    |b| matches!(ev, Input::PointerMove { x, y } if b.contains(*x, *y)),
                );
                inside.then_some(false)
            }
            _ => None,
        }
    }

    fn cell_bounds(&self, row: usize, col: usize) -> Option<Bounds> {
        let (_, _, x0, x1) = self.col_spans().find(|(c, ..)| *c == col)?;
        let d = self.disp_of(row);
        let (top, bot) = (self.row_edge(d), self.row_edge(d + 1));
        Some(Bounds::new(
            x0.max(self.geo.body.x0),
            top.max(self.geo.body.y0),
            x1.min(self.geo.body.x1),
            bot.min(self.geo.body.y1),
        ))
        .filter(|b| b.w() > 0.0 && b.h() > 0.0)
    }

    fn paint_edit(&mut self, cx: &mut PaintCx<'_, '_>) {
        let Some(row) = self
            .editing
            .as_ref()
            .and_then(|e| self.model.row_of_key(e.key))
        else {
            return;
        };
        let Some(col) = self.editing.as_ref().map(|e| e.col) else {
            return;
        };
        let Some(b) = self.cell_bounds(row, col) else {
            return;
        };
        let s = cx.scale;
        let look = cx.look(&cx.theme.input);
        let clip = cx.painter.clip();
        let bp = snap(b, s).intersect(&clip);
        if bp.is_empty() {
            return;
        }
        cx.painter.set_clip(bp);
        let bp = snap(b, s);
        if let Some(bg) = look.bg {
            cx.painter.fill(bp, bg);
        }
        let fw = cx.line(cx.theme.metrics.border);
        cx.painter.frame(bp, fw, look.focus);
        let st = cx.theme.text_style(&look);
        let Some(e) = self.editing.as_mut() else {
            return;
        };
        if e.layout.as_ref().is_none_or(|l| l.scale() != s) {
            e.layout = Some(cx.text.layout(e.edit.text(), st, None, s));
        }
        let Some(l) = e.layout.as_ref() else { return };
        let pad = look.pad_x.max(1.0);
        let caret = l.caret(e.edit.caret().min(l.text_len()));
        let inner_w = (b.w() - 2.0 * pad).max(1.0);
        let scroll = (caret.x - inner_w + 1.0).max(0.0);
        let ox = b.x0 + pad - scroll;
        let oy = b.y0 + crate::geom::px((b.h() - l.height()) / 2.0 * s, 1.0) as f32 / s;
        e.origin = (ox, oy);
        let (pxo, pyo) = (
            crate::geom::px(ox * s, 1.0) as f32,
            crate::geom::px(oy * s, 1.0) as f32,
        );
        let inner = bp.inset(fw).intersect(&clip);
        cx.painter.set_clip(inner);
        cx.painter.text(cx.text, l, pxo, pyo, look.fg);
        l.selection_rects_with(e.edit.selection(), |r| {
            let rp = snap(
                Bounds::new(ox + r.x, oy + r.y, ox + r.x + r.w, oy + r.y + r.h),
                s,
            )
            .intersect(&inner);
            if rp.is_empty() {
                return;
            }
            cx.painter.set_clip(rp);
            cx.painter.fill(rp, look.selection);
            cx.painter.text(cx.text, l, pxo, pyo, look.selection_text);
        });
        cx.painter.set_clip(inner);
        if !e.edit.has_selection() {
            let x = px(ox + caret.x, s);
            let y0 = px(oy + caret.y, s);
            let y1 = px(oy + caret.y + caret.h, s);
            cx.painter
                .fill(PxRect::new(x, y0, x + cx.line(1.0), y1), look.fg);
        }
        cx.painter.set_clip(clip);
    }

    fn key_input(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        let n = self.model.len();
        let (ctrl, shift) = (k.mods.ctrl, k.mods.shift);
        if k.mods.alt || k.mods.logo {
            return false;
        }
        if k.key == Key::F(2) && !ctrl && !shift {
            let col = self.columns.iter().position(|c| c.visible && c.editable);
            if let (Some(c), Some(r)) = (col, self.cursor_row()) {
                let key = self.model.key(r);
                self.begin_edit(key, c);
                cx.repaint();
                return true;
            }
            return false;
        }
        let printable = k
            .text
            .as_deref()
            .filter(|t| !ctrl && !t.is_empty() && t.chars().all(|c| !c.is_control()));
        if k.key == Key::Escape && !self.typed.is_empty() {
            self.typed.clear();
            return true;
        }
        if printable.is_none() {
            self.typed.clear();
        }
        let page = ((self.view_h() / self.row_h.max(1.0)).floor() as usize)
            .saturating_sub(1)
            .max(1);
        let cur = self.cursor_row();
        let target = match k.key {
            Key::Up => Some(cur.map_or(0, |c| c.saturating_sub(1))),
            Key::Down => Some(cur.map_or(0, |c| c + 1)),
            Key::PageUp => Some(cur.map_or(0, |c| c.saturating_sub(page))),
            Key::PageDown => Some(cur.map_or(0, |c| c + page)),
            Key::Home => Some(0),
            Key::End => Some(n.saturating_sub(1)),
            _ => None,
        };
        if let Some(t) = target {
            if n == 0 {
                return false;
            }
            self.pick(cx, t, ctrl, shift, true);
            return true;
        }
        match k.key {
            Key::Left | Key::Right => {
                let Some(r) = cur.filter(|_| self.model.is_tree()) else {
                    let step = self.row_h * 2.0;
                    let d = if k.key == Key::Left { -step } else { step };
                    if self.scroll_by(d, 0.0) {
                        cx.repaint();
                    }
                    return true;
                };
                let exp = self.model.expanded(r);
                if k.key == Key::Right {
                    match exp {
                        Some(false) => self.toggle_node(cx, r, true),
                        Some(true)
                            if r + 1 < n && self.model.depth(r + 1) > self.model.depth(r) =>
                        {
                            self.pick(cx, r + 1, false, false, false);
                        }
                        _ => {}
                    }
                } else if exp == Some(true) {
                    self.toggle_node(cx, r, false);
                } else if let Some(p) = self.model.parent_row(r) {
                    self.pick(cx, p, false, false, false);
                }
                true
            }
            Key::Enter => {
                let Some(c) = cur else { return false };
                cx.emit(Event::RowActivated(cx.id, self.model.key(c)));
                true
            }
            Key::Space if ctrl || self.typed.is_empty() => {
                let Some(c) = cur else { return false };
                self.pick(cx, c, ctrl, false, false);
                true
            }
            Key::Char('a') if ctrl && self.multi => {
                let model = &self.model;
                self.sel.select_all(n, &|r| model.key(r));
                cx.repaint();
                let key = cur.map(|r| self.model.key(r));
                cx.emit(Event::RowSelected(cx.id, key));
                true
            }
            Key::Menu | Key::F(10) if k.key == Key::Menu || shift => {
                if let Some(c) = cur {
                    let b = self.row_bounds(c).unwrap_or(self.geo.body);
                    self.context_at_row(cx, c, b.x0 + self.row_h, b.y1);
                } else {
                    cx.emit(Event::RowContext(
                        cx.id,
                        None,
                        Point::new(self.geo.body.x0, self.geo.body.y0),
                    ));
                }
                true
            }
            _ => {
                let Some(t) = printable else { return false };
                let t = t.to_string();
                let typed = self.typed.clone();
                if let Some(r) = self.type_ahead(&t) {
                    let buf = self.typed.clone();
                    self.pick(cx, r, false, false, false);
                    self.typed = buf;
                } else {
                    self.typed = typed;
                }
                true
            }
        }
    }

    fn bar_press(&mut self, cx: &mut Cx<'_>, x: f32, y: f32) -> bool {
        let (xp, yp) = (px(x, cx.scale), px(y, cx.scale));
        let inside = |s: PxRect| xp >= s.x0 && xp < s.x1 && yp >= s.y0 && yp < s.y1;
        if let Some((s, t)) = self.vbar
            && inside(s)
        {
            let at = yp - s.y0;
            match scrollbar::part(t, at) {
                Part::Thumb => {
                    self.grab = Some(Grab::Bar {
                        vertical: true,
                        at: at - t.pos,
                    });
                }
                p => {
                    let o = scrollbar::page_to(
                        self.offset_y as f32,
                        self.view_h(),
                        self.row_h,
                        self.max_y() as f32,
                        p,
                    );
                    self.offset_y = f64::from(o).clamp(0.0, self.max_y());
                }
            }
            cx.repaint();
            return true;
        }
        if let Some((s, t)) = self.hbar
            && inside(s)
        {
            let at = xp - s.x0;
            match scrollbar::part(t, at) {
                Part::Thumb => {
                    self.grab = Some(Grab::Bar {
                        vertical: false,
                        at: at - t.pos,
                    });
                }
                p => {
                    self.offset_x = scrollbar::page_to(
                        self.offset_x,
                        self.geo.body.w(),
                        self.row_h,
                        self.max_x(),
                        p,
                    );
                }
            }
            cx.repaint();
            return true;
        }
        false
    }

    fn click(&mut self, cx: &mut Cx<'_>, row: usize, count: u8) {
        let (ctrl, shift) = (cx.mods.ctrl, cx.mods.shift);
        self.pick(cx, row, ctrl, shift, false);
        let activate = if self.single_click {
            count == 1 && !ctrl && !shift
        } else {
            count == 2
        };
        if activate {
            cx.emit(Event::RowActivated(cx.id, self.model.key(row)));
        }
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
        let look = cx.look(&cx.theme.list);
        let sb = cx.look(&cx.theme.scrollbar);
        let mut hlook = cx.theme.header.clone();
        if let Some(o) = &self.header_override {
            o.apply(&mut hlook);
        }
        let s = cx.scale;
        self.sync(cx.bounds, cx.theme, cx.scale, sb.overlay);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let clip = cx.painter.clip();
        let area = clip.intersect(&cx.px);
        let body_px = snap(self.geo.body, s).intersect(&area);
        let pad = px(look.pad_x, s);
        let bw = cx.line(cx.theme.metrics.bevel);
        let win = self.window();
        let body_x0 = self.geo.body.x0;
        let st = cx.theme.text_style(&look);
        self.faces.sync(st, |b, i| {
            let mut t = b.clone();
            t.tabular_numerals = i & 1 != 0;
            if i & 2 != 0 {
                t.weight = 700.0;
            }
            t
        });
        let tree = self.model.is_tree();
        let first_col = self.first_visible_col();
        let ring = cx.focused && cx.window_focused;
        let cursor = self.cursor_row();
        let step = self.indent();
        let gst = cx.theme.text_style(&hlook);
        for d in win {
            let (top, bot) = (self.row_edge(d), self.row_edge(d + 1));
            let rp = snap(Bounds::new(self.geo.body.x0, top, self.geo.body.x1, bot), s);
            let vis = rp.intersect(&body_px);
            if vis.is_empty() {
                continue;
            }
            cx.painter.set_clip(vis);
            let i = match self.slot(d) {
                Slot::Row(r) => r,
                Slot::Head(k) => {
                    if let Some(bg) = hlook.bg {
                        cx.painter.fill(rp, bg);
                    }
                    let label = self.heads.get(k).map_or("", |h| h.1.as_str());
                    let ly = cx.text.layout_elided(
                        label,
                        gst,
                        self.geo.body.w() - 2.0 * hlook.pad_x,
                        s,
                        rot_text::Elide::End,
                    );
                    let (_, y) = text_origin(within(rp, s), rp, 0, &ly, s);
                    cx.painter.text(
                        cx.text,
                        &ly,
                        (rp.x0 + px(hlook.pad_x, s)) as f32,
                        y,
                        hlook.fg,
                    );
                    continue;
                }
            };
            let selected = self.sel.contains(self.model.key(i));
            let (bg, fg, muted) = if selected {
                (
                    Some(look.selection),
                    look.selection_text,
                    look.selection_text,
                )
            } else if self.hover_row == Some(i) {
                (look.bg_hover, look.fg, look.muted)
            } else if i % 2 == 1 && look.stripe.is_some() {
                (look.stripe, look.fg, look.muted)
            } else {
                (None, look.fg, look.muted)
            };
            if let Some(bg) = bg {
                cx.painter.fill(rp, bg);
            }
            for (ci, col, x0, x1) in spans(&self.columns, &self.order, body_x0 - self.offset_x) {
                let cb = snap(Bounds::new(x0, top, x1, bot), s);
                let cell_px = PxRect::new(cb.x0, rp.y0, cb.x1, rp.y1);
                let cell_clip = vis.intersect(&cell_px);
                if cell_clip.is_empty() {
                    continue;
                }
                let lead_col = tree && Some(ci) == first_col;
                let mut indent = if lead_col {
                    (self.model.depth(i) as f32 + 1.0) * step
                } else {
                    0.0
                };
                cx.painter.set_clip(cell_clip);

                if Some(ci) == first_col {
                    let thumb = self.model.thumbnail(i);
                    let name = self.model.icon(i);
                    if thumb.is_some() || name.is_some() {
                        let sz = cx.theme.metrics.row_icon();
                        let ix = cell_px.x0 + pad + px(indent, s);
                        let area = PxRect::new(ix, rp.y0, ix + px(sz, s), rp.y1);
                        super::paint_icon(cx, name.as_deref(), thumb.as_ref(), sz, area, None);
                        indent += sz + look.pad_x;
                    }
                }
                if lead_col && let Some(open) = self.model.expanded(i) {
                    let sz = tri_px(self.row_h, s);
                    let dx = cell_px.x0
                        + pad
                        + px(self.model.depth(i) as f32 * step, s)
                        + (px(step, s) - sz) / 2;
                    let dy = rp.y0 + (rp.h() - sz) / 2;
                    self.triangles.draw(
                        cx.painter,
                        PxRect::new(dx, dy, dx + sz, dy + sz),
                        if open { Tri::Down } else { Tri::Right },
                        fg,
                    );
                }
                let avail = ((x1 - x0) - 2.0 * look.pad_x - indent).max(0.0);
                let cell = self.model.cell(i, ci);
                let face = self.faces.get(st, face_index(col.numeric, cell.bold));
                let layout =
                    cx.text
                        .layout_elided(&cell.text, face, avail, s, rot_text::Elide::End);
                let wpx = (layout.width() * s).ceil() as i32;
                let mut inner = cell_px;
                inner.x0 += px(indent, s);
                let x = aligned_x(inner, pad, wpx, col.align);
                let (_, y) = text_origin(within(rp, s), rp, 0, &layout, s);
                let c = match (selected, cell.tone) {
                    (true, _) | (false, Tone::Normal) => fg,
                    (false, Tone::Muted) => muted,
                    (false, t) => cx.theme.tone(&look, t),
                };
                cx.painter.text(cx.text, &layout, x as f32, y, c);
                if !selected {
                    super::paint_marks(cx, &layout, (x as f32, y), &cell.marks, &look);
                }
            }
            cx.painter.set_clip(vis);
            if self.drop_key == Some(self.model.key(i)) {
                cx.painter.frame(rp, bw * 2, look.focus);
            }
            if ring && cursor == Some(i) {
                cx.painter
                    .frame(rp, cx.line(cx.theme.metrics.border), look.focus);
            }
        }

        let head_px = snap(self.geo.header, s);
        let hvis = head_px.intersect(&area);
        if !hvis.is_empty() {
            cx.painter.set_clip(hvis);
            if let Some(bg) = hlook.bg {
                cx.painter.fill(head_px, bg);
            }
            let hst = cx.theme.text_style(&hlook);
            let max_x = snap(self.geo.body, s).x1;
            let tri = tri_px(self.row_h, s);
            let hpad = px(hlook.pad_x, s);
            for (ci, col, x0, x1) in spans(&self.columns, &self.order, body_x0 - self.offset_x) {
                let cb = snap(
                    Bounds::new(x0, self.geo.header.y0, x1, self.geo.header.y1),
                    s,
                );
                let cell_clip = hvis.intersect(&PxRect::new(cb.x0, cb.y0, cb.x1.min(max_x), cb.y1));
                if cell_clip.is_empty() {
                    continue;
                }
                cx.painter.set_clip(cell_clip);
                let pressed = self.press_head == Some(ci) && self.grab.is_none();
                let hover = self.hover_head == Some(ci) && self.grab.is_none();
                let bg = if pressed {
                    hlook.bg_pressed
                } else if hover {
                    hlook.bg_hover
                } else {
                    hlook.bg
                };
                if let Some(bg) = bg {
                    cx.painter.fill(cb, bg);
                }
                edge_frame(cx.painter, &hlook, cb, bw, pressed);
                let sorted = self.sort.filter(|(c, _)| *c == ci).map(|(_, d)| d);
                let reserve = if sorted.is_some() { tri + hpad } else { 0 };
                let avail = (x1 - x0 - 2.0 * hlook.pad_x - reserve as f32 / s).max(0.0);
                let ly = cx
                    .text
                    .layout_elided(&col.title, hst, avail, s, rot_text::Elide::End);
                let wpx = (ly.width() * s).ceil() as i32;
                let text_box = PxRect::new(cb.x0, cb.y0, cb.x1 - reserve, cb.y1);
                let x = aligned_x(text_box, hpad, wpx, col.align);
                let (_, y) = text_origin(within(cb, s), cb, 0, &ly, s);
                cx.painter.text(cx.text, &ly, x as f32, y, hlook.fg);
                if let Some(d) = sorted {
                    let tx = cb.x1 - hpad - tri;
                    let ty = cb.y0 + (cb.h() - tri) / 2;
                    self.triangles.draw(
                        cx.painter,
                        PxRect::new(tx, ty, tx + tri, ty + tri),
                        if d == SortDir::Asc {
                            Tri::Up
                        } else {
                            Tri::Down
                        },
                        hlook.fg,
                    );
                }
            }
        }
        if let Some(Grab::Move { col, at }) = self.grab
            && !hvis.is_empty()
        {
            let x = self.drop_x(col, at);
            let w = bw * 2;
            let px_x = snap(Bounds::new(x, self.geo.header.y0, x, self.geo.header.y1), s).x0;
            cx.painter.set_clip(hvis);
            cx.painter.fill(
                PxRect::new(px_x - w / 2, head_px.y0, px_x - w / 2 + w, head_px.y1),
                look.focus,
            );
        }
        cx.painter.set_clip(clip);
        if self.model.len() == 0
            && let Some(e) = &self.empty
        {
            e.paint(cx, &look, self.geo.body);
        }
        self.paint_edit(cx);

        self.vbar = None;
        self.hbar = None;
        let min = px(cx.theme.metrics.control_h / 2.0, s);
        let bevel = cx.line(cx.theme.metrics.bevel);
        let drag_v = matches!(self.grab, Some(Grab::Bar { vertical: true, .. }));
        let drag_h = matches!(
            self.grab,
            Some(Grab::Bar {
                vertical: false,
                ..
            })
        );
        if let Some(strip) = self.geo.vstrip {
            let sp = snap(strip, s);
            if let Some(t) = scrollbar::thumb(
                sp.h(),
                self.view_h(),
                self.content_h() as f32,
                self.offset_y as f32,
                min,
            ) {
                cx.painter.set_clip(area);
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bevel,
                    sp,
                    scrollbar::vertical_rects(sp, t),
                    drag_v,
                );
                self.vbar = Some((sp, t));
            }
        }
        if let Some(strip) = self.geo.hstrip {
            let sp = snap(strip, s);
            if let Some(t) = scrollbar::thumb(
                sp.w(),
                self.geo.body.w(),
                self.content_w(),
                self.offset_x,
                min,
            ) {
                cx.painter.set_clip(area);
                scrollbar::paint(
                    cx.painter,
                    &sb,
                    bevel,
                    sp,
                    scrollbar::horizontal_rects(sp, t),
                    drag_h,
                );
                self.hbar = Some((sp, t));
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let overlay = cx.look(&cx.theme.scrollbar).overlay;
        self.sync(cx.bounds, cx.theme, cx.scale, overlay);
        if let Some(used) = self.edit_input(cx, ev) {
            return used;
        }
        match ev {
            Input::Popup(PopupResult::Chosen(path)) => {
                if let Some(cmd) = self.context.as_mut().and_then(|m| m.activate(path)) {
                    cx.emit(Event::Command(cmd));
                }
                true
            }
            Input::Popup(_) => true,
            Input::Key(k) => self.key_input(cx, k),
            Input::Scroll {
                dx,
                dy,
                steps120_x,
                steps120_y,
            } => {
                let detent = ROWS_PER_DETENT * self.row_h / 120.0;
                let v = if *steps120_y != 0 {
                    *steps120_y as f32 * detent
                } else {
                    *dy
                };
                let h = if *steps120_x != 0 {
                    *steps120_x as f32 * detent
                } else {
                    *dx
                };

                let (h, v) = if self.max_y() <= 0.0 && h == 0.0 {
                    (v, 0.0)
                } else {
                    (h, v)
                };
                let moved = self.scroll_by(h, f64::from(v));
                if moved {
                    cx.repaint();
                }
                moved
            }
            Input::PointerMove { x, y } => {
                let slop = cx.theme.metrics.md;
                if self.reorderable
                    && self.grab.is_none()
                    && let Some(c) = self.press_head
                    && (*x - self.head_press_x).abs() > slop
                {
                    self.press_head = None;
                    self.grab = Some(Grab::Move { col: c, at: *x });
                    cx.repaint_rect(self.geo.header);
                    return true;
                }
                if self.grab.is_none()
                    && let Some(p) = &self.press
                    && ((*x - p.at.x).abs() > slop || (*y - p.at.y).abs() > slop)
                {
                    let key = self.model.key(p.row);
                    self.press = None;
                    cx.emit(Event::DragStarted(cx.id, Some(key)));
                    return true;
                }
                match self.grab {
                    Some(Grab::Move { col, .. }) => {
                        self.grab = Some(Grab::Move { col, at: *x });
                        cx.repaint_rect(self.geo.header);
                        return true;
                    }
                    Some(Grab::Resize {
                        col,
                        start_x,
                        start_w,
                    }) => {
                        let Some(c) = self.columns.get_mut(col) else {
                            return true;
                        };
                        let w = resize_width(start_w, *x - start_x, c.min_w, c.max_w);
                        if w != c.width {
                            c.width = w;
                            c.user_sized = true;
                            self.sync(cx.bounds, cx.theme, cx.scale, overlay);
                            cx.repaint();
                        }
                        return true;
                    }
                    Some(Grab::Bar { vertical, at }) => {
                        if vertical && let Some((s, t)) = self.vbar {
                            let p = px(*y, cx.scale) - s.y0 - at;
                            let o = scrollbar::offset_at(s.h(), t.len, p, self.max_y() as f32);
                            self.offset_y = f64::from(o);
                        } else if let Some((s, t)) = self.hbar {
                            let p = px(*x, cx.scale) - s.x0 - at;
                            self.offset_x = scrollbar::offset_at(s.w(), t.len, p, self.max_x());
                        }
                        cx.repaint();
                        return true;
                    }
                    None => {}
                }
                let row = self.row_at(*x, *y);
                if row != self.hover_row {
                    let old = self.hover_row;
                    self.hover_row = row;
                    self.damage_rows(cx, &[old, row]);
                }
                let head = self.in_header(*y).then(|| self.col_at(*x)).flatten();
                let edge = self.edge_at(*x, *y).is_some();
                if head != self.hover_head || edge != self.hover_edge {
                    self.hover_head = head;
                    self.hover_edge = edge;
                    cx.repaint_rect(self.geo.header);
                }
                false
            }
            Input::PointerLeave => {
                if self.grab.is_none() {
                    let old = self.hover_row.take();
                    self.damage_rows(cx, &[old]);
                    if self.hover_head.take().is_some() || self.hover_edge {
                        self.hover_edge = false;
                        cx.repaint_rect(self.geo.header);
                    }
                }
                false
            }
            Input::Press {
                button,
                x,
                y,
                count,
            } => {
                self.typed.clear();
                if *button == BUTTON_LEFT && self.bar_press(cx, *x, *y) {
                    return true;
                }
                if self.in_header(*y) {
                    if *button == BUTTON_RIGHT {
                        cx.emit(Event::HeaderContext(cx.id, Point::new(*x, *y)));
                        return true;
                    }
                    if *button != BUTTON_LEFT {
                        return false;
                    }
                    if let Some((c, w)) = self
                        .edge_at(*x, *y)
                        .and_then(|c| Some((c, self.columns.get(c)?.width)))
                    {
                        self.grab = Some(Grab::Resize {
                            col: c,
                            start_x: *x,
                            start_w: w,
                        });
                        return true;
                    }
                    self.head_press_x = *x;
                    self.press_head = self.col_at(*x).filter(|c| {
                        self.columns
                            .get(*c)
                            .is_some_and(|c| c.sortable || self.reorderable)
                    });
                    cx.repaint_rect(self.geo.header);
                    return true;
                }
                let Some(row) = self.row_at(*x, *y) else {
                    if *button == BUTTON_RIGHT {
                        cx.emit(Event::RowContext(cx.id, None, Point::new(*x, *y)));
                        return true;
                    }
                    return false;
                };
                if *button == BUTTON_RIGHT {
                    self.context_at_row(cx, row, *x, *y);
                    return true;
                }
                if *button != BUTTON_LEFT {
                    return false;
                }

                let lead = self
                    .col_spans()
                    .find(|(i, ..)| Some(*i) == self.first_visible_col())
                    .map(|(_, _, x0, _)| x0);
                if self.model.is_tree()
                    && self.model.expanded(row).is_some()
                    && let Some(x0) = lead
                {
                    let left =
                        x0 + cx.theme.list.pad_x + self.model.depth(row) as f32 * self.indent();
                    if *x >= left && *x < left + self.indent() {
                        let open = self.model.expanded(row) == Some(true);
                        self.toggle_node(cx, row, !open);
                        return true;
                    }
                }
                if self.drag_source {
                    let key = self.model.key(row);
                    let plain = !cx.mods.ctrl && !cx.mods.shift;
                    let picked = !(plain && self.sel.contains(key));
                    if picked {
                        self.click(cx, row, *count);
                    }
                    self.press = Some(RowPress {
                        row,
                        at: Point::new(*x, *y),
                        count: *count,
                        picked,
                    });
                    return true;
                }
                self.click(cx, row, *count);
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                if let Some(p) = self.press.take()
                    && !p.picked
                {
                    self.click(cx, p.row, p.count);
                }
                match self.grab.take() {
                    Some(Grab::Move { col, at }) => {
                        if self.move_column(col, at) {
                            cx.emit(Event::ColumnsChanged(cx.id));
                        }
                        cx.repaint();
                        return true;
                    }
                    Some(Grab::Resize { .. }) => {
                        cx.emit(Event::ColumnsChanged(cx.id));
                        cx.repaint();
                        return true;
                    }
                    Some(Grab::Bar { .. }) => {
                        cx.repaint();
                        return true;
                    }
                    None => {}
                }
                if let Some(c) = self.press_head.take() {
                    cx.repaint_rect(self.geo.header);
                    if self.in_header(*y)
                        && self.col_at(*x) == Some(c)
                        && self.columns.get(c).is_some_and(|c| c.sortable)
                    {
                        let (col, dir) = next_sort(self.sort, c);
                        self.sort = Some((col, dir));
                        cx.emit(Event::SortRequested(cx.id, col, dir));
                    }
                }
                true
            }
            Input::FocusIn | Input::FocusOut => {
                if matches!(ev, Input::FocusOut) {
                    self.typed.clear();
                }
                let c = self.cursor_row();
                self.damage_rows(cx, &[c]);
                false
            }
            _ => false,
        }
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
