//! Virtualized table (and, through [`super::tree`], tree table).
//!
//! The application owns the data behind a [`TableModel`]: row count, a
//! stable `u64` key per row, cell text. Nothing is created per row: only the
//! rows inside the viewport are asked for, shaped, painted and exported to
//! assistive technology, so memory and paint time follow the viewport, not
//! the row count. Cell text goes through the shared shaped-text cache
//! ([`TextSystem::layout_elided`]): a repaint shapes nothing and a scroll
//! shapes only the cells of the rows that just appeared. Vertical offsets are
//! `f64` so tens of millions of rows stay pixel exact.
//!
//! Behaviour (selection by key, sort requests, column resize, keyboard)
//! lives in the pure helpers at the top and in [`Table`]'s input handling;
//! appearance only reads the `Look`s (`Theme::list` for the body,
//! `Theme::header` for headers; per-instance overrides through
//! `Ui::set_look` and [`Table::header_look`]; `Look::stripe` shades every
//! second row when wanted).

use super::{text_origin, within};
use crate::widget::{Constraint, MeasureCx, Measured};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Display;
use std::ops::Range;

use rot_text::{Align, TextLayout, TextStyle};
use rot_theme::Rgba;

use super::faces::Faces;
use crate::edit::Step;
use crate::geom::{Bounds, PxRect, px, snap};
use crate::popup::{PopupResult, PopupSpec, WidgetPopup};
use crate::scrollbar::{self, Part, Thumb};
use crate::theme::{Edge, LookOverride, Tone};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, CellAccess, CursorShape, Cx, EditCmd, Event, HeaderAccess,
    Input, Key, KeyPress, PaintCx, Point, Request, Role, RowAccess, TableAccess, Widget,
};
use crate::widgets::menu::{Menu, MenuPanel};

// ---------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------

/// Sort direction of a column.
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

/// What a header click asks for: the clicked column again flips its
/// direction, another column starts ascending.
pub fn next_sort(current: Option<(usize, SortDir)>, column: usize) -> (usize, SortDir) {
    match current {
        Some((c, d)) if c == column => (c, d.toggled()),
        _ => (column, SortDir::Asc),
    }
}

/// Width of a column dragged by `delta` from the width `start` it had when
/// the drag began, within `[min, max]`.
pub fn resize_width(start: f32, delta: f32, min: f32, max: f32) -> f32 {
    (start + delta).clamp(min, max.max(min))
}

/// Rows that touch the viewport `[offset, offset + view_h)` (logical px).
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

/// Largest scroll offset for `n` rows.
pub fn max_row_offset(n: usize, row_h: f32, view_h: f32) -> f64 {
    (n as f64 * f64::from(row_h) - f64::from(view_h)).max(0.0)
}

/// The smallest change of `offset` that brings `row` fully into view.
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

/// The pieces of a table's box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Geo {
    pub header: Bounds,
    /// The viewport of the rows (without classic scrollbar strips).
    pub body: Bounds,
    pub vstrip: Option<Bounds>,
    pub hstrip: Option<Bounds>,
}

/// Split `bounds` into header, body and scrollbar strips. A classic bar
/// takes `bar` px from the body; an overlay bar takes nothing.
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

/// Row selection by stable key. Ranges and the anchor are resolved by the
/// caller from row indices, so the set survives sorting and model updates.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    // ROT-GAP(ui-selection-all): Ctrl+A stores every key; select-all on
    // huge tables should be "all except" (inverted set) instead.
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
    pub fn clear(&mut self) {
        self.keys.clear();
    }
    /// Plain click: only this row, which becomes anchor and cursor.
    pub fn set_single(&mut self, key: u64) {
        self.keys.clear();
        self.keys.insert(key);
        self.anchor = Some(key);
        self.cursor = Some(key);
    }
    /// Ctrl+click: flip one row; it becomes anchor and cursor.
    pub fn toggle(&mut self, key: u64) {
        if !self.keys.remove(&key) {
            self.keys.insert(key);
        }
        self.anchor = Some(key);
        self.cursor = Some(key);
    }
    /// Move the cursor without changing what is selected.
    pub fn set_cursor(&mut self, key: u64) {
        self.cursor = Some(key);
    }
    /// Shift+click / Shift+arrows: rows `a..=b` (either order), replacing
    /// the selection unless `additive`; the anchor stays, the cursor moves
    /// to `b`.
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
    /// Ctrl+A.
    pub fn select_all(&mut self, n: usize, key_of: &dyn Fn(usize) -> u64) {
        self.keys = (0..n).map(key_of).collect();
        if n > 0 {
            self.anchor.get_or_insert_with(|| key_of(0));
            self.cursor.get_or_insert_with(|| key_of(0));
        }
    }
    /// Keep only keys for which `f` holds (model updates).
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

// ---------------------------------------------------------------------
// Model and columns
// ---------------------------------------------------------------------

/// One cell: text and an optional style. The text is borrowed from the
/// model when it can be (`Cell::text(&self.names[row])`), so painting a
/// cell allocates nothing; a model that computes its text hands over a
/// `String`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell<'a> {
    pub text: Cow<'a, str>,
    /// Semantic colour, resolved when painting (selected rows invert).
    pub tone: Tone,
    pub bold: bool,
}

impl<'a> Cell<'a> {
    pub fn text(t: impl Into<Cow<'a, str>>) -> Cell<'a> {
        Cell {
            text: t.into(),
            ..Cell::default()
        }
    }
    /// A number (use with a numeric [`Column`]: right aligned, tabular
    /// numerals).
    pub fn number(n: impl Display) -> Cell<'static> {
        Cell::text(n.to_string())
    }
    pub fn tone(mut self, t: Tone) -> Cell<'a> {
        self.tone = t;
        self
    }
    /// Shorthand for `tone(Tone::Muted)`.
    pub fn muted(self) -> Cell<'a> {
        self.tone(Tone::Muted)
    }
    pub fn bold(mut self, b: bool) -> Cell<'a> {
        self.bold = b;
        self
    }
}

/// What a tree model did on an expand/collapse request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expand {
    Unchanged,
    /// The visible rows changed.
    Changed,
    /// Expanded, but the children must be supplied by the app
    /// ([`Event::TreeExpandRequested`]).
    NeedsChildren,
}

/// The data of a table, owned by the application (inside the widget, read
/// through [`Table::model`] / [`Table::model_mut`]). Rows are addressed by
/// index for painting and by a stable `u64` key for everything that must
/// survive sorting and updates (selection, cursor).
pub trait TableModel: 'static {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Stable key of a row (unique in the model).
    fn key(&self, row: usize) -> u64;
    fn cell(&self, row: usize, column: usize) -> Cell<'_>;
    /// Row of a key. The default scans; models over millions of rows keep
    /// an index.
    fn row_of_key(&self, key: u64) -> Option<usize> {
        (0..self.len()).find(|r| self.key(*r) == key)
    }
    /// A tree: the first column is indented and carries disclosure
    /// triangles; Left/Right collapse and expand.
    fn is_tree(&self) -> bool {
        false
    }
    fn depth(&self, _row: usize) -> usize {
        0
    }
    /// `Some(expanded)` for rows that have children.
    fn expanded(&self, _row: usize) -> Option<bool> {
        None
    }
    fn set_expanded(&mut self, _row: usize, _expanded: bool) -> Expand {
        Expand::Unchanged
    }
    fn parent_row(&self, _row: usize) -> Option<usize> {
        None
    }
    /// Icon name (or absolute path) of a row: drawn before the first
    /// column's text and in the icon grid view of the same model. Borrow it
    /// from the model when you can; resolving it is the image loader's job
    /// (never stat or read here, this runs while painting).
    fn icon(&self, _row: usize) -> Option<Cow<'_, str>> {
        None
    }
    /// A decoded preview of a row, drawn instead of [`TableModel::icon`]
    /// (aspect kept, centred): at row height in the table, at icon size
    /// in the icon grid. Cheap to return (images are shared); the app
    /// decodes off the UI thread and calls `rows_changed` (or `update`)
    /// when one arrives.
    fn thumbnail(&self, _row: usize) -> Option<crate::Image> {
        None
    }
}

/// How a column gets its width. All variants follow the body font and the
/// density, so a table keeps its proportions when either changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColumnWidth {
    /// This many average characters of the body text.
    Chars(f32),
    /// A share of the width the other columns leave, by weight.
    Fr(f32),
    /// The widest of the title and the first rows' cells.
    Auto,
}

/// Rows that [`ColumnWidth::Auto`] looks at.
const AUTO_ROWS: usize = 64;
/// Text whose mean advance is the width of one "character".
const ADVANCE_SAMPLE: &str = "etaoinshrdlucmfwypvbgkjqxz0123456789 ";

/// A column: title, alignment, width and behaviour. `width` is the
/// resolved logical px (from `spec`, or what the user dragged it to);
/// `min_w` is the resolved minimum.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub title: String,
    pub align: Align,
    /// `None`: `Metrics::column_w`.
    pub spec: Option<ColumnWidth>,
    /// Minimum in characters; `None`: `Metrics::column_min_w`.
    pub min_chars: Option<f32>,
    pub width: f32,
    pub min_w: f32,
    pub max_w: f32,
    /// The user (or restored state) set `width`; `spec` no longer applies.
    pub user_sized: bool,
    pub resizable: bool,
    pub sortable: bool,
    /// Tabular numerals (and right alignment by default).
    pub numeric: bool,
    pub visible: bool,
    /// Cells can be edited in place (F2, [`Table::begin_edit`]).
    pub editable: bool,
    /// Editing starts with the text before the last `.` selected (file
    /// names); the whole text otherwise.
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
    /// The width in average body characters.
    pub fn chars(self, n: f32) -> Column {
        self.width(ColumnWidth::Chars(n))
    }
    /// The minimum width in average body characters.
    pub fn min_chars(mut self, n: f32) -> Column {
        self.min_chars = Some(n);
        self
    }
    pub fn align(mut self, a: Align) -> Column {
        self.align = a;
        self
    }
    /// Tabular numerals, right aligned.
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
    /// Editable in place; `stem`: start with the name before the last `.`
    /// selected (file names).
    pub fn editable(mut self, e: bool, stem: bool) -> Column {
        self.editable = e;
        self.edit_stem = stem;
        self
    }
}

// ---------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------

/// The visible `columns` laid out from `x`: index, column, left and right
/// edge. A function of the columns alone so painting can iterate them while
/// it changes other fields of the table.
fn spans(columns: &[Column], mut x: f32) -> impl Iterator<Item = (usize, &Column, f32, f32)> + '_ {
    columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.visible)
        .map(move |(i, c)| {
            let x0 = x;
            x += c.width;
            (i, c, x0, x)
        })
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

/// Anti-aliased triangles (sort indicator, disclosure), their paths kept
/// per direction and size so painting one builds nothing.
#[derive(Default)]
struct Triangles {
    paths: Vec<(Tri, i32, i32, tiny_skia::Path)>,
}

impl Triangles {
    /// Distinct sizes kept before the list starts over (a scale change).
    const KEEP: usize = 8;

    /// A filled triangle in `c` filling `area`, a rectangle of whole
    /// physical pixels.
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

/// Which of the table's body faces a cell uses.
fn face_index(numeric: bool, bold: bool) -> usize {
    usize::from(numeric) | usize::from(bold) << 1
}

/// Edge of the indicator triangle: odd, ~30 % of the row height.
fn tri_px(row_h: f32, scale: f32) -> i32 {
    px(row_h * 0.3, scale).max(3) | 1
}

// ---------------------------------------------------------------------
// The widget
// ---------------------------------------------------------------------

/// Wheel scroll in rows per detent.
const ROWS_PER_DETENT: f32 = 3.0;
/// Pointer slack around a column edge that grabs it (logical px).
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
}

/// A virtualized, sortable, resizable table over a [`TableModel`].
pub struct Table<M: TableModel> {
    model: M,
    columns: Vec<Column>,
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
    geo: Geo,
    /// Mean character advance of the body text: style key and logical px.
    advance: Option<(u64, f32)>,
    /// What [`ColumnWidth::Auto`] columns were last sized for: style key
    /// and row count.
    auto_key: Option<(u64, usize)>,
    /// Body text as regular/bold, proportional/tabular (see [`face_index`]).
    faces: Faces<4>,
    triangles: Triangles,
    vbar: Option<(PxRect, Thumb)>,
    hbar: Option<(PxRect, Thumb)>,
    context: Option<Menu>,
    editing: Option<CellEdit>,
}

/// An in-place edit of one cell (rename): the editing model, the text it
/// started from and the shaped text while visible.
struct CellEdit {
    key: u64,
    col: usize,
    edit: crate::edit::TextEdit,
    original: String,
    layout: Option<TextLayout>,
    /// Text origin of the last paint (logical), for clicks.
    origin: (f32, f32),
}

impl<M: TableModel> Table<M> {
    pub fn new(columns: Vec<Column>, model: M) -> Table<M> {
        Table {
            model,
            columns,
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
            geo: Geo::default(),
            advance: None,
            auto_key: None,
            faces: Faces::default(),
            triangles: Triangles::default(),
            vbar: None,
            hbar: None,
            context: None,
            editing: None,
        }
    }

    /// A menu the table opens itself at a row context request (right click,
    /// Menu key, Shift+F10), after the row is selected; the chosen item
    /// arrives as `Event::Command`. `Event::RowContext` is still emitted.
    pub fn with_context_menu(mut self, menu: Menu) -> Table<M> {
        self.context = Some(menu);
        self
    }

    /// The context menu, to enable or disable items for the selection.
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

    /// Ctrl/Shift click, Shift+arrows and Ctrl+A select several rows.
    pub fn multi(mut self, yes: bool) -> Table<M> {
        self.multi = yes;
        self
    }

    /// A plain click on a row activates it (a double click does nothing
    /// more); Ctrl/Shift clicks only select, and Enter always activates.
    pub fn single_click(mut self, yes: bool) -> Table<M> {
        self.single_click = yes;
        self
    }

    /// Rows the table asks for in its intrinsic height.
    pub fn visible_rows(mut self, n: usize) -> Table<M> {
        self.visible_rows = n.max(1);
        self
    }

    /// Appearance of this table's headers only (the body follows
    /// `Ui::set_look`).
    pub fn header_look(mut self, o: LookOverride) -> Table<M> {
        self.header_override = Some(o);
        self
    }

    /// Initial sort indicator (the app has already sorted the data).
    pub fn with_sort(mut self, column: usize, dir: SortDir) -> Table<M> {
        self.sort = Some((column, dir));
        self
    }

    pub fn model(&self) -> &M {
        &self.model
    }

    /// Change the data; call [`Table::refresh`] (or [`Table::rows_changed`])
    /// afterwards. With `Ui::get_mut_quiet` only the rows you name are
    /// repainted.
    pub fn model_mut(&mut self) -> &mut M {
        &mut self.model
    }

    /// Run `f` on the model, then reconcile selection, cursor and scroll.
    pub fn update<R>(&mut self, f: impl FnOnce(&mut M) -> R) -> R {
        let r = f(&mut self.model);
        self.refresh();
        r
    }

    /// The model changed (rows added, removed, re-sorted): drop selected
    /// keys that no longer exist, keep the cursor on its key (or at its row
    /// index when the key is gone) and clamp the scroll position. Returns whether the selection lost rows.
    pub fn refresh(&mut self) -> bool {
        self.reconcile(None)
    }

    fn reconcile(&mut self, fallback: Option<u64>) -> bool {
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

    /// Rows `range` changed in place (same keys): the part of the table to
    /// repaint, for `Ui::damage_bounds`. Their text is looked up again by
    /// content, so nothing needs forgetting.
    pub fn rows_changed(&self, range: Range<usize>) -> Option<Bounds> {
        let vis = self.window();
        let (a, b) = (range.start.max(vis.start), range.end.min(vis.end));
        if a >= b {
            return None;
        }
        let (r0, r1) = (self.row_bounds(a)?, self.row_bounds(b - 1)?);
        Some(Bounds::new(r0.x0, r0.y0, r0.x1, r1.y1))
    }

    // Columns -----------------------------------------------------------

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    pub fn set_column_width(&mut self, column: usize, w: f32) {
        if let Some(c) = self.columns.get_mut(column) {
            c.width = w.clamp(c.min_w, c.max_w.max(c.min_w));
            c.user_sized = true;
        }
    }

    /// Show or hide a column (at least one stays visible); true if it
    /// changed.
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

    // Sort --------------------------------------------------------------

    pub fn sort(&self) -> Option<(usize, SortDir)> {
        self.sort
    }

    /// Set the sort indicator; true if it changed.
    pub fn set_sort(&mut self, s: Option<(usize, SortDir)>) -> bool {
        let changed = self.sort != s;
        self.sort = s;
        changed
    }

    // Selection ---------------------------------------------------------

    pub fn selection(&self) -> &Selection {
        &self.sel
    }

    /// Selected keys in row order of the current model.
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

    /// Row of the cursor, if any.
    pub fn cursor_row(&self) -> Option<usize> {
        self.sel.cursor().and_then(|k| self.model.row_of_key(k))
    }

    /// Select exactly these keys (unknown keys are ignored).
    pub fn select_keys(&mut self, keys: &[u64]) {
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
    }

    /// Select one row and scroll it into view.
    pub fn select_row(&mut self, row: usize) {
        if row < self.model.len() {
            self.sel.set_single(self.model.key(row));
            self.cursor_hint = row;
            self.ensure_visible(row);
        }
    }

    pub fn clear_selection(&mut self) {
        self.sel.clear();
    }

    pub fn scroll_to_row(&mut self, row: usize) {
        self.ensure_visible(row.min(self.model.len().saturating_sub(1)));
    }

    /// Vertical scroll offset in logical px.
    pub fn scroll_y(&self) -> f64 {
        self.offset_y
    }

    pub fn set_scroll_y(&mut self, y: f64) {
        self.offset_y = y.clamp(0.0, self.max_y().max(0.0));
    }

    /// First and last+1 visible row (as of the last layout).
    pub fn visible_window(&self) -> Range<usize> {
        self.window()
    }

    // Geometry ----------------------------------------------------------

    fn content_w(&self) -> f32 {
        self.columns
            .iter()
            .filter(|c| c.visible)
            .map(|c| c.width)
            .sum()
    }

    fn content_h(&self) -> f64 {
        self.model.len() as f64 * f64::from(self.row_h)
    }

    fn view_h(&self) -> f32 {
        self.geo.body.h()
    }

    fn max_y(&self) -> f64 {
        max_row_offset(self.model.len(), self.row_h, self.view_h())
    }

    fn max_x(&self) -> f32 {
        (self.content_w() - self.geo.body.w()).max(0.0)
    }

    fn sync(&mut self, bounds: Bounds, theme: &crate::Theme, overlay: bool) {
        self.row_h = theme.metrics.control_h;
        let room = bounds.w()
            - if overlay {
                0.0
            } else {
                theme.metrics.scrollbar
            };
        self.share_remaining(room);
        self.geo = geometry(
            bounds,
            theme.metrics.control_h,
            self.content_w(),
            self.content_h(),
            theme.metrics.scrollbar,
            overlay,
        );
        self.offset_y = self.offset_y.clamp(0.0, self.max_y());
        self.offset_x = self.offset_x.clamp(0.0, self.max_x());
    }

    /// Mean advance of one body character, measured from the font.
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

    /// Resolve the widths of columns the user has not sized: `Chars`,
    /// `Auto` and the default from the font and density, and the minimums.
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

    /// Width of column `col` for its title and its first rows' cells.
    fn auto_content(&self, cx: &mut MeasureCx<'_>, style: &TextStyle, col: usize, pad: f32) -> f32 {
        let title = self.columns.get(col).map_or("", |c| c.title.as_str());
        let mut w = cx.text.layout(title, style, None, cx.scale).width();
        for row in 0..self.model.len().min(AUTO_ROWS) {
            let cell = self.model.cell(row, col);
            w = w.max(cx.text.layout(&cell.text, style, None, cx.scale).width());
        }
        w + pad
    }

    /// Give the `Fr` columns the width the others leave in `avail`, by
    /// weight, but never less than their minimum.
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
        visible_rows(self.offset_y, self.view_h(), self.row_h, self.model.len())
    }

    /// Logical y of the top edge of `row` (`row + 1` is its bottom edge, so
    /// neighbours share the very same `f32` and snap onto one pixel line).
    fn row_edge(&self, row: usize) -> f32 {
        let first = (self.offset_y / f64::from(self.row_h)).floor().max(0.0) as usize;
        let frac = (self.offset_y - first as f64 * f64::from(self.row_h)) as f32;
        self.geo.body.y0 - frac + (row as f32 - first as f32) * self.row_h
    }

    /// Logical box of a visible row, clipped to the viewport.
    fn row_bounds(&self, row: usize) -> Option<Bounds> {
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
        (r >= 0.0 && (r as usize) < self.model.len()).then_some(r as usize)
    }

    fn ensure_visible(&mut self, row: usize) {
        if self.row_h > 0.0 {
            self.offset_y = offset_for_row(
                self.offset_y,
                row,
                self.row_h,
                self.view_h(),
                self.model.len(),
            );
        }
    }

    /// Visible columns with their left and right edge in window
    /// coordinates (scrolled).
    fn col_spans(&self) -> impl Iterator<Item = (usize, &Column, f32, f32)> + '_ {
        spans(&self.columns, self.geo.body.x0 - self.offset_x)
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

    /// The resizable column whose right edge is under `x`.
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
        self.columns.iter().position(|c| c.visible)
    }

    /// Indent step (and disclosure width) of a tree level.
    fn indent(&self) -> f32 {
        self.row_h * 0.75
    }

    // Selection actions (shared by pointer and keyboard) ----------------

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

    /// Apply a selection gesture on `row`: plain = only it, Ctrl = toggle
    /// (or with `move_only` just move the cursor), Shift = range from the
    /// anchor (Ctrl+Shift adds). Local changes repaint only the rows
    /// involved.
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

    /// Row matching the typed prefix in the sort column (or the first
    /// visible one), searching from the cursor and wrapping.
    fn type_ahead(&mut self, text: &str) -> Option<usize> {
        let n = self.model.len();
        if n == 0 {
            return None;
        }
        self.typed.push_str(&text.to_lowercase());
        let col = self.type_column();
        let cur = self.cursor_row().unwrap_or(0);
        // A first letter moves on from the current row; more letters
        // refine from it.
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

    /// Start editing cell `(key, column)` in place (Rename). False if the
    /// row or a visible editable column is missing. Enter or focus-out
    /// commits ([`Event::CellEdited`] when the text changed), Esc cancels.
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

    /// The cell being edited, if any.
    pub fn editing(&self) -> Option<(u64, usize)> {
        self.editing.as_ref().map(|e| (e.key, e.col))
    }

    /// End an edit: `commit` reports a changed text as
    /// [`Event::CellEdited`].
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
                // A click elsewhere commits, then acts as usual.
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

    /// Logical bounds of a visible cell.
    fn cell_bounds(&self, row: usize, col: usize) -> Option<Bounds> {
        let (_, _, x0, x1) = self.col_spans().find(|(c, ..)| *c == col)?;
        let (top, bot) = (self.row_edge(row), self.row_edge(row + 1));
        Some(Bounds::new(
            x0.max(self.geo.body.x0),
            top.max(self.geo.body.y0),
            x1.min(self.geo.body.x1),
            bot.min(self.geo.body.y1),
        ))
        .filter(|b| b.w() > 0.0 && b.h() > 0.0)
    }

    /// Draw the edit box over its cell: the input look, the text, the
    /// selection inverted and the caret.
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
                    // No match: keep the old prefix.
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
        self.row_h = m.control_h;
        let avail = c.width.limit().unwrap_or(m.table_w);
        let look = cx.look(&cx.theme.list);
        self.resolve_widths(cx, &look, avail);
        Measured::from((
            self.content_w().min(m.table_w),
            m.control_h * (self.visible_rows as f32 + 1.0),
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
        self.sync(cx.bounds, cx.theme, sb.overlay);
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
        for i in win {
            let (top, bot) = (self.row_edge(i), self.row_edge(i + 1));
            let rp = snap(Bounds::new(self.geo.body.x0, top, self.geo.body.x1, bot), s);
            let vis = rp.intersect(&body_px);
            if vis.is_empty() {
                continue;
            }
            cx.painter.set_clip(vis);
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
            for (ci, col, x0, x1) in spans(&self.columns, body_x0 - self.offset_x) {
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
                // The row's icon leads the first visible column.
                if Some(ci) == first_col {
                    let thumb = self.model.thumbnail(i);
                    let name = self.model.icon(i);
                    if thumb.is_some() || name.is_some() {
                        let sz = (self.row_h - 4.0).max(8.0).floor();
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
            }
            cx.painter.set_clip(vis);
            if ring && cursor == Some(i) {
                cx.painter
                    .frame(rp, cx.line(cx.theme.metrics.border), look.focus);
            }
        }
        // Header, over the rows' strip.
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
            for (ci, col, x0, x1) in spans(&self.columns, body_x0 - self.offset_x) {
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
        cx.painter.set_clip(clip);
        self.paint_edit(cx);
        // Scrollbars.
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
        self.sync(cx.bounds, cx.theme, overlay);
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
                // Without vertical overflow the wheel scrolls sideways.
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
                match self.grab {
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
                            self.sync(cx.bounds, cx.theme, overlay);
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
                    self.press_head = self
                        .col_at(*x)
                        .filter(|c| self.columns.get(*c).is_some_and(|c| c.sortable));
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
                // Disclosure triangle of a tree row.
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
                self.click(cx, row, *count);
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                match self.grab.take() {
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
                    if self.in_header(*y) && self.col_at(*x) == Some(c) {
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
                .map(|i| {
                    let (top, bot) = (self.row_edge(i), self.row_edge(i + 1));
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
