//! A month of days: the calendar's month view (full mode, event chips in
//! the cells) and the small month of date pickers (compact mode).
//!
//! The pure part is [`MonthView`] (which date is in which cell) and
//! [`GridGeometry`] (where each cell, chip and button is); the widget keeps
//! the selection and the shown month, and paints from its [`crate::Look`].
//! Names and the first day of the week come from `rot_core::locale`.

use crate::widget::{Constraint, MeasureCx, Measured};
use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::geom::{Bounds, PxRect, snap};
use crate::theme::{Look, Tone};
use crate::widget::{
    Access, BUTTON_LEFT, BUTTON_RIGHT, Cx, Event, Input, Key, PaintCx, Point, Role, Widget,
};
use rot_core::locale::{self, CivilDate, DateStyle, Weekday};

/// Weeks shown for every month (the grid never changes height).
pub const WEEKS: usize = 6;

/// One entry of a day: a chip in full mode, a dot in compact mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayItem {
    /// Reported as `Event::RowActivated` / `RowContext` when the chip is
    /// clicked.
    pub key: u64,
    pub text: String,
    pub tone: Tone,
}

/// Which date is in which cell of the six-week grid of a month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonthView {
    pub year: i32,
    pub month: u8,
    /// The date in the top-left cell.
    pub first: CivilDate,
}

impl MonthView {
    /// The grid of `month` (clamped to 1..=12) with weeks starting on
    /// `first_weekday`; the week of the 1st is the first row.
    pub fn new(year: i32, month: u8, first_weekday: Weekday) -> MonthView {
        let month = month.clamp(1, 12);
        let start = CivilDate::new(year.clamp(1, 9999), month, 1).unwrap_or(CivilDate::MIN);
        MonthView {
            year: start.year(),
            month,
            first: start.week_start(first_weekday),
        }
    }

    pub fn date(&self, row: usize, col: usize) -> CivilDate {
        self.first.add_days((row * 7 + col) as i64)
    }

    /// The cell showing `d`, if it is in the grid.
    pub fn cell_of(&self, d: CivilDate) -> Option<(usize, usize)> {
        let n = d.days() - self.first.days();
        (0..(WEEKS * 7) as i64)
            .contains(&n)
            .then_some((n as usize / 7, n as usize % 7))
    }

    /// Is `d` in the month itself (not a day of a neighbouring month)?
    pub fn in_month(&self, d: CivilDate) -> bool {
        (d.year(), d.month()) == (self.year, self.month)
    }

    /// ISO week number of a row (of its Thursday).
    pub fn week_number(&self, row: usize) -> u8 {
        let first = self.date(row, 0);
        let to_thursday = Weekday::Thursday.days_since(first.weekday());
        first.add_days(to_thursday as i64).iso_week().1
    }
}

/// Where everything is, in logical window coordinates. Edges between
/// neighbouring cells are the same number, so snapped cells leave no gaps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridGeometry {
    pub bounds: Bounds,
    /// Height of the month/year row with the arrows (0 = none).
    pub header_h: f32,
    pub names_h: f32,
    /// Width of the week-number column (0 = none).
    pub weeks_w: f32,
    /// Height of the day-number line inside a full-mode cell.
    pub number_h: f32,
    pub chip_h: f32,
}

impl GridGeometry {
    fn grid_top(&self) -> f32 {
        self.bounds.y0 + self.header_h + self.names_h
    }

    fn edge_x(&self, i: usize) -> f32 {
        let x0 = self.bounds.x0 + self.weeks_w;
        x0 + (self.bounds.x1 - x0) * i as f32 / 7.0
    }

    fn edge_y(&self, i: usize) -> f32 {
        let y0 = self.grid_top();
        y0 + (self.bounds.y1 - y0) * i as f32 / WEEKS as f32
    }

    pub fn cell(&self, row: usize, col: usize) -> Bounds {
        Bounds::new(
            self.edge_x(col),
            self.edge_y(row),
            self.edge_x(col + 1),
            self.edge_y(row + 1),
        )
    }

    /// The weekday name above column `col`.
    pub fn name(&self, col: usize) -> Bounds {
        Bounds::new(
            self.edge_x(col),
            self.bounds.y0 + self.header_h,
            self.edge_x(col + 1),
            self.grid_top(),
        )
    }

    /// The week-number cell of a row.
    pub fn week(&self, row: usize) -> Bounds {
        Bounds::new(
            self.bounds.x0,
            self.edge_y(row),
            self.bounds.x0 + self.weeks_w,
            self.edge_y(row + 1),
        )
    }

    /// (previous, next, title) of the header.
    pub fn header(&self) -> (Bounds, Bounds, Bounds) {
        let b = self.bounds;
        let (y0, y1) = (b.y0, b.y0 + self.header_h);
        let side = self.header_h.min(b.w() / 3.0);
        (
            Bounds::new(b.x0, y0, b.x0 + side, y1),
            Bounds::new(b.x1 - side, y0, b.x1, y1),
            Bounds::new(b.x0 + side, y0, b.x1 - side, y1),
        )
    }

    pub fn cell_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let inside =
            x >= self.edge_x(0) && x < self.edge_x(7) && y >= self.grid_top() && y < self.bounds.y1;
        inside.then(|| {
            let col = (0..7).rev().find(|c| x >= self.edge_x(*c)).unwrap_or(0);
            let row = (0..WEEKS).rev().find(|r| y >= self.edge_y(*r)).unwrap_or(0);
            (row, col)
        })
    }

    /// How many entries a full-mode cell shows of `n`: all that fit, with
    /// the last line given to "+N more" when some do not.
    pub fn visible_chips(&self, cell: Bounds, n: usize) -> usize {
        let fit = ((cell.h() - self.number_h) / self.chip_h).floor().max(0.0) as usize;
        if n <= fit { n } else { fit.saturating_sub(1) }
    }

    /// Chip `i` of a full-mode cell (the "+N more" line is the one after
    /// the last visible chip).
    pub fn chip(&self, cell: Bounds, i: usize) -> Bounds {
        let y0 = cell.y0 + self.number_h + self.chip_h * i as f32;
        Bounds::new(cell.x0, y0, cell.x1, (y0 + self.chip_h).min(cell.y1))
    }

    /// The chip index at `y` inside `cell` (may be the "+N more" line).
    pub fn chip_at(&self, cell: Bounds, y: f32) -> Option<usize> {
        let rel = y - (cell.y0 + self.number_h);
        (rel >= 0.0).then(|| (rel / self.chip_h) as usize)
    }
}

/// A month view with a selected day.
///
/// Compact mode shows day numbers and a dot on days with entries; full
/// mode fills the cells with chips and "+N more" lines. Days of the
/// neighbouring months are muted. Keys: arrows move the day (Left/Right by
/// 1, Up/Down by 7), Home/End the first/last day of the month,
/// PageUp/PageDown the month (with Ctrl the year), Enter activates.
/// Events: [`Event::SelectionChanged`]`(id, 0)` when the selected day
/// changes by the user, [`Event::Activated`]`(id, 0)` (Enter, double click;
/// a single click with [`DateGrid::activate_on_click`]),
/// [`Event::RowActivated`]`(id, key)` (a chip), [`Event::RowContext`] (right
/// click or the Menu key), [`Event::Changed`] when the user changes the
/// shown month.
pub struct DateGrid {
    view: MonthView,
    selected: CivilDate,
    today: Option<CivilDate>,
    first_weekday: Weekday,
    compact: bool,
    week_numbers: bool,
    header: bool,
    activate_on_click: bool,
    items: BTreeMap<CivilDate, Vec<DayItem>>,
    hover: Option<(usize, usize)>,
    over_nav: Option<bool>,
    /// The header's month and year text for the month it was made for.
    title: Option<((i32, u8), String)>,
    /// Reused for the rare formatted label ("+3 more").
    scratch: String,
    /// Geometry of the last paint (assistive technology reads the cells).
    last: Option<GridGeometry>,
}

/// Day and ISO week numbers as text, so painting a grid formats nothing.
const NUMBERS: [&str; 54] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32",
    "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48",
    "49", "50", "51", "52", "53",
];

fn number_text(n: u32) -> &'static str {
    usize::try_from(n)
        .ok()
        .and_then(|n| NUMBERS.get(n))
        .copied()
        .unwrap_or("")
}

impl DateGrid {
    pub fn new(year: i32, month: u8) -> DateGrid {
        let first_weekday = locale::first_weekday();
        let view = MonthView::new(year, month, first_weekday);
        DateGrid {
            selected: CivilDate::new(view.year, view.month, 1).unwrap_or(CivilDate::MIN),
            view,
            today: None,
            first_weekday,
            compact: false,
            week_numbers: false,
            header: false,
            activate_on_click: false,
            items: BTreeMap::new(),
            hover: None,
            over_nav: None,
            title: None,
            scratch: String::new(),
            last: None,
        }
    }

    /// Small month for pickers: day numbers and one dot per busy day.
    pub fn compact(mut self, on: bool) -> DateGrid {
        self.compact = on;
        self
    }

    /// A column of ISO week numbers.
    pub fn week_numbers(mut self, on: bool) -> DateGrid {
        self.week_numbers = on;
        self
    }

    pub fn first_weekday(mut self, w: Weekday) -> DateGrid {
        self.first_weekday = w;
        self.view = MonthView::new(self.view.year, self.view.month, w);
        self
    }

    /// A row with the month and year and ‹ › buttons above the grid.
    pub fn header(mut self, on: bool) -> DateGrid {
        self.header = on;
        self
    }

    /// A single click on a day also emits [`Event::Activated`] (pickers).
    pub fn activate_on_click(mut self, on: bool) -> DateGrid {
        self.activate_on_click = on;
        self
    }

    pub fn month(&self) -> (i32, u8) {
        (self.view.year, self.view.month)
    }

    pub fn view(&self) -> &MonthView {
        &self.view
    }

    /// Show another month; true if it changed.
    pub fn set_month(&mut self, year: i32, month: u8) -> bool {
        let v = MonthView::new(year, month, self.first_weekday);
        let changed = (v.year, v.month) != self.month();
        self.view = v;
        changed
    }

    pub fn selected(&self) -> CivilDate {
        self.selected
    }

    /// Select a day and show its month; true if anything changed.
    pub fn select(&mut self, d: CivilDate) -> bool {
        let moved = self.set_month(d.year(), d.month());
        let changed = d != self.selected;
        self.selected = d;
        moved || changed
    }

    /// The day drawn as today (`None`: none).
    pub fn set_today(&mut self, d: CivilDate) -> bool {
        let changed = self.today != Some(d);
        self.today = Some(d);
        changed
    }

    /// Replace the entries of the days (dots or chips); true if changed.
    pub fn set_items(&mut self, items: BTreeMap<CivilDate, Vec<DayItem>>) -> bool {
        let changed = items != self.items;
        self.items = items;
        changed
    }

    pub(crate) fn geometry(&self, b: Bounds, m: &crate::theme::Metrics) -> GridGeometry {
        let h = m.control_h;
        GridGeometry {
            bounds: b,
            header_h: if self.header { h } else { 0.0 },
            names_h: if self.compact { (h * 0.8).round() } else { h },
            weeks_w: if self.week_numbers {
                (h * 1.0).round()
            } else {
                0.0
            },
            number_h: (h * 0.9).round(),
            chip_h: (h * 0.7).round(),
        }
    }

    /// Move the selection by the user: shows its month, emits what changed.
    fn move_to(&mut self, cx: &mut Cx<'_>, d: CivilDate) {
        let month_changed = self.set_month(d.year(), d.month());
        if d != self.selected {
            self.selected = d;
            cx.emit(Event::SelectionChanged(cx.id, 0));
        }
        if month_changed {
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }

    fn shift_month(&mut self, cx: &mut Cx<'_>, months: i32) {
        // The selection travels along (clamped to the shorter month).
        let d = self.selected.add_months(months);
        self.move_to(cx, d);
    }

    /// The text style of a day grid: the list face, or the strong one.
    fn face<'a>(theme: &'a crate::Theme, look: &'a Look, bold: bool) -> &'a rot_text::TextStyle {
        if bold && look.face.is_none() {
            theme.role_style(rot_theme::TextRole::Strong)
        } else {
            theme.text_style(look)
        }
    }

    fn cell_label(&self, d: CivilDate) -> String {
        let n = self.items.get(&d).map_or(0, Vec::len);
        let date = locale::format_date(d, DateStyle::Long);
        match n {
            0 => date,
            1 => format!("{date}, 1 entry"),
            n => format!("{date}, {n} entries"),
        }
    }
}

impl Widget for DateGrid {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let g = self.geometry(Bounds::from_size(0.0, 0.0), &m);
        let (cw, ch) = if self.compact {
            (m.control_h * 1.25, m.control_h)
        } else {
            (m.control_h * 3.0, m.control_h * 2.5)
        };
        Measured::from((
            g.weeks_w + cw * 7.0,
            g.header_h + g.names_h + ch * WEEKS as f32,
        ))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.list);
        let m = cx.theme.metrics;
        let s = cx.scale;
        let g = self.geometry(cx.bounds, &m);
        self.last = Some(g);
        let lw = cx.line(1.0);
        let pad = crate::geom::px(m.xs, s);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let clip = cx.painter.clip();
        let mut scratch = std::mem::take(&mut self.scratch);
        let draw = |cx: &mut PaintCx<'_, '_>,
                    area: PxRect,
                    text: &str,
                    bold: bool,
                    c: rot_theme::Rgba,
                    align: i8| {
            let l = cx
                .text
                .layout_cached(text, Self::face(cx.theme, &look, bold), None, s);
            let tw = crate::geom::px(l.width(), s);
            let x = match align {
                -1 => area.x0 + pad,
                1 => area.x1 - pad - tw,
                _ => area.x0 + (area.w() - tw) / 2,
            };
            let (_, y) = super::text_origin(super::within(area, s), area, 0, &l, s);
            cx.painter.set_clip(clip.intersect(&area));
            cx.painter.text(cx.text, &l, x as f32, y, c);
            cx.painter.set_clip(clip);
        };

        // Header: ‹ Month Year ›.
        if self.header {
            let (prev, next, title) = g.header();
            let month = (self.view.year, self.view.month);
            if self.title.as_ref().is_none_or(|(m, _)| *m != month) {
                let first = CivilDate::new(month.0, month.1, 1).unwrap_or(CivilDate::MIN);
                self.title = Some((month, locale::format_date(first, DateStyle::MonthYear)));
            }
            if let Some((_, t)) = &self.title {
                draw(cx, snap(title, s), t, true, look.fg, 0);
            }
            for (b, glyph, which) in [(prev, "\u{2039}", false), (next, "\u{203a}", true)] {
                let r = snap(b, s);
                if self.over_nav == Some(which)
                    && let Some(h) = look.bg_hover
                {
                    cx.painter.fill(r, h);
                }
                draw(cx, r, glyph, true, look.fg, 0);
            }
        }
        // Weekday names and week numbers.
        for col in 0..7 {
            let w = self.first_weekday.plus(col as i64);
            let name = locale::weekday_name(w, true);
            draw(cx, snap(g.name(col), s), name, false, look.muted, 0);
        }
        if self.week_numbers {
            for row in 0..WEEKS {
                draw(
                    cx,
                    snap(g.week(row), s),
                    number_text(u32::from(self.view.week_number(row))),
                    false,
                    look.muted,
                    0,
                );
            }
        }
        // Grid lines (full mode): the separator colour behind the cells.
        let grid = snap(
            Bounds::new(g.edge_x(0), g.grid_top(), g.edge_x(7), cx.bounds.y1),
            s,
        );
        if !self.compact {
            cx.painter.fill(grid, look.border);
        }
        for row in 0..WEEKS {
            for col in 0..7 {
                let d = self.view.date(row, col);
                let cb = g.cell(row, col);
                let mut r = snap(cb, s);
                let area = r;
                if !self.compact {
                    // The cell sits inside its right and bottom line.
                    r = PxRect::new(r.x0, r.y0, r.x1 - lw, r.y1 - lw);
                }
                let selected = d == self.selected;
                let hovered = self.hover == Some((row, col));
                let bg = if selected {
                    Some(look.selection)
                } else if hovered {
                    look.bg_hover
                } else {
                    look.bg
                };
                if let Some(bg) = bg {
                    cx.painter.fill(r, bg);
                }
                let in_month = self.view.in_month(d);
                let fg = if selected {
                    look.selection_text
                } else if in_month {
                    look.fg
                } else {
                    look.muted
                };
                let today = self.today == Some(d);
                if today {
                    cx.painter.frame(r, lw, fg);
                }
                let number = number_text(u32::from(d.day()));
                let items = self.items.get(&d).map(Vec::as_slice).unwrap_or(&[]);
                if self.compact {
                    draw(cx, r, number, today, fg, 0);
                    if !items.is_empty() {
                        // One dot (a small square) under the number.
                        let side = cx.line(m.xs * 0.75).max(2);
                        let x = r.x0 + (r.w() - side) / 2;
                        let y = r.y1 - side - pad.max(lw);
                        cx.painter.fill(PxRect::new(x, y, x + side, y + side), fg);
                    }
                    continue;
                }
                let nb = Bounds::new(cb.x0, cb.y0, cb.x1, cb.y0 + g.number_h);
                let nr = PxRect::new(r.x0, snap(nb, s).y0, r.x1, snap(nb, s).y1.min(r.y1));
                draw(cx, nr, number, today, fg, 1);
                let shown = g.visible_chips(cb, items.len());
                for (i, it) in items.iter().take(shown).enumerate() {
                    let cr = snap(g.chip(cb, i), s);
                    let cr = PxRect::new(cr.x0 + lw, cr.y0, cr.x1 - lw * 2, cr.y1.min(r.y1));
                    let tone = if selected {
                        look.selection_text
                    } else {
                        cx.tone(&look, it.tone)
                    };
                    let bar = cx.line(m.xs * 0.75).max(2);
                    cx.painter.fill(
                        PxRect::new(cr.x0, cr.y0 + lw, cr.x0 + bar, cr.y1 - lw),
                        tone,
                    );
                    let text_area = PxRect::new(cr.x0 + bar, cr.y0, cr.x1, cr.y1);
                    draw(cx, text_area, &it.text, false, fg, -1);
                }
                if shown < items.len() {
                    let cr = snap(g.chip(cb, shown), s);
                    let cr = PxRect::new(cr.x0 + lw, cr.y0, cr.x1 - lw * 2, cr.y1.min(r.y1));
                    scratch.clear();
                    // Writing to a `String` cannot fail.
                    let _ = write!(scratch, "+{} more", items.len() - shown);
                    let c = if selected {
                        look.selection_text
                    } else {
                        look.muted
                    };
                    draw(cx, cr, &scratch, false, c, -1);
                }
                let _ = area;
            }
        }
        self.scratch = scratch;
        if !self.compact {
            cx.painter.frame(grid, lw, look.border);
        }
        if cx.focused && cx.window_focused {
            cx.painter.frame(cx.px, cx.line(m.border), look.focus);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let m = cx.theme.metrics;
        let g = self.geometry(cx.bounds, &m);
        match ev {
            Input::PointerMove { x, y } => {
                let hover = g.cell_at(*x, *y);
                let nav = if self.header {
                    let (p, n, _) = g.header();
                    if p.contains(*x, *y) {
                        Some(false)
                    } else if n.contains(*x, *y) {
                        Some(true)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if hover != self.hover || nav != self.over_nav {
                    self.hover = hover;
                    self.over_nav = nav;
                    cx.repaint();
                }
                false
            }
            Input::PointerLeave => {
                if self.hover.take().is_some() | self.over_nav.take().is_some() {
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button,
                x,
                y,
                count,
            } if *button == BUTTON_LEFT || *button == BUTTON_RIGHT => {
                cx.request_focus();
                if self.header && *button == BUTTON_LEFT {
                    let (p, n, _) = g.header();
                    if p.contains(*x, *y) {
                        self.shift_month_view(cx, -1);
                        return true;
                    }
                    if n.contains(*x, *y) {
                        self.shift_month_view(cx, 1);
                        return true;
                    }
                }
                let Some((row, col)) = g.cell_at(*x, *y) else {
                    return true;
                };
                let d = self.view.date(row, col);
                let cell = g.cell(row, col);
                let items = self.items.get(&d).map_or(0, Vec::len);
                let chip = (!self.compact)
                    .then(|| g.chip_at(cell, *y))
                    .flatten()
                    .filter(|i| *i < g.visible_chips(cell, items));
                self.move_to(cx, d);
                let key = chip.and_then(|i| self.items.get(&d)?.get(i).map(|it| it.key));
                if *button == BUTTON_RIGHT {
                    cx.emit(Event::RowContext(cx.id, key, Point::new(*x, *y)));
                } else if let Some(k) = key {
                    cx.emit(Event::RowActivated(cx.id, k));
                } else if *count >= 2 || self.activate_on_click {
                    cx.emit(Event::Activated(cx.id, 0));
                }
                true
            }
            Input::Release { .. } => true,
            Input::Key(k) if !k.mods.alt && !k.mods.logo => {
                let sel = self.selected;
                let year = k.mods.ctrl;
                match k.key {
                    Key::Left if !year => self.move_to(cx, sel.add_days(-1)),
                    Key::Right if !year => self.move_to(cx, sel.add_days(1)),
                    Key::Up if !year => self.move_to(cx, sel.add_days(-7)),
                    Key::Down if !year => self.move_to(cx, sel.add_days(7)),
                    Key::Home if !year => {
                        self.move_to(cx, sel.month_start());
                    }
                    Key::End if !year => {
                        self.move_to(cx, sel.month_end());
                    }
                    Key::PageUp => self.shift_month(cx, if year { -12 } else { -1 }),
                    Key::PageDown => self.shift_month(cx, if year { 12 } else { 1 }),
                    Key::Enter if !year => cx.emit(Event::Activated(cx.id, 0)),
                    Key::Menu => {
                        let at = self
                            .view
                            .cell_of(sel)
                            .map_or(cx.bounds, |(r, c)| g.cell(r, c));
                        cx.emit(Event::RowContext(cx.id, None, Point::new(at.x0, at.y1)));
                    }
                    _ => return false,
                }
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
        true
    }

    fn press_feedback(&self) -> bool {
        false
    }

    fn invalidate(&mut self) {
        self.title = None;
    }

    fn access(&self) -> Access {
        // The cells are not widgets: they are exported as items with the
        // bounds of the last paint.
        let items = self
            .last
            .map(|g| {
                (0..WEEKS)
                    .flat_map(|r| (0..7).map(move |c| (r, c)))
                    .map(|(r, c)| {
                        let d = self.view.date(r, c);
                        (self.cell_label(d), d == self.selected, g.cell(r, c))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Access {
            role: Role::Group,
            label: Some("Calendar".into()),
            value: Some(format!(
                "{}, selected {}",
                locale::format_date(
                    CivilDate::new(self.view.year, self.view.month, 1).unwrap_or(CivilDate::MIN),
                    DateStyle::MonthYear,
                ),
                locale::format_date(self.selected, DateStyle::Long)
            )),
            items,
            ..Access::default()
        }
    }
}

impl DateGrid {
    /// ‹ and › in the header: show the neighbouring month; the selection
    /// stays where it is (it may then be outside the shown month).
    fn shift_month_view(&mut self, cx: &mut Cx<'_>, months: i32) {
        let first = CivilDate::new(self.view.year, self.view.month, 1).unwrap_or(CivilDate::MIN);
        let n = first.add_months(months);
        if self.set_month(n.year(), n.month()) {
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u8, day: u8) -> CivilDate {
        CivilDate::new(y, m, day).unwrap()
    }

    #[test]
    fn the_grid_starts_in_the_week_of_the_first() {
        // December 2026 starts on a Tuesday.
        let v = MonthView::new(2026, 12, Weekday::Monday);
        assert_eq!(v.first, d(2026, 11, 30));
        assert_eq!(v.date(0, 1), d(2026, 12, 1));
        assert_eq!(v.date(5, 6), d(2027, 1, 10));
        let v = MonthView::new(2026, 12, Weekday::Sunday);
        assert_eq!(v.first, d(2026, 11, 29));
        let v = MonthView::new(2026, 12, Weekday::Saturday);
        assert_eq!(v.first, d(2026, 11, 28));
        // A month starting on the first weekday has no days before it.
        let v = MonthView::new(2026, 6, Weekday::Monday);
        assert_eq!(v.first, d(2026, 6, 1));
        // Every month fits: the longest (31 days, starting on the last
        // weekday) needs all six rows.
        let v = MonthView::new(2026, 8, Weekday::Monday); // Aug 1 is a Saturday
        assert_eq!(v.cell_of(d(2026, 8, 31)), Some((5, 0)));
        let v = MonthView::new(2027, 5, Weekday::Monday); // May 1 is a Saturday
        assert_eq!(v.cell_of(d(2027, 5, 31)), Some((5, 0)));
        let v = MonthView::new(2026, 8, Weekday::Sunday);
        assert_eq!(v.cell_of(d(2026, 8, 31)), Some((5, 1)));
    }

    #[test]
    fn cells_and_dates_map_both_ways() {
        let v = MonthView::new(2028, 2, Weekday::Monday);
        for row in 0..WEEKS {
            for col in 0..7 {
                let date = v.date(row, col);
                assert_eq!(v.cell_of(date), Some((row, col)));
                assert_eq!(date.weekday(), Weekday::Monday.plus(col as i64));
            }
        }
        assert!(v.in_month(d(2028, 2, 29)));
        assert!(!v.in_month(d(2028, 3, 1)));
        assert_eq!(v.cell_of(v.first.add_days(-1)), None);
        assert_eq!(v.cell_of(v.first.add_days(42)), None);
        // Out-of-range input is clamped, not a panic.
        let v = MonthView::new(0, 99, Weekday::Monday);
        assert_eq!((v.year, v.month), (1, 12));
        let v = MonthView::new(99_999, 0, Weekday::Monday);
        assert_eq!((v.year, v.month), (9999, 1));
    }

    #[test]
    fn week_numbers_are_iso_weeks_of_the_row() {
        let v = MonthView::new(2026, 1, Weekday::Monday);
        assert_eq!(v.week_number(0), 1);
        assert_eq!(v.week_number(1), 2);
        // A Sunday-first grid still numbers by the ISO week of its Thursday.
        let v = MonthView::new(2026, 1, Weekday::Sunday);
        assert_eq!(v.week_number(0), 1);
        let v = MonthView::new(2021, 1, Weekday::Monday);
        assert_eq!(v.week_number(0), 53, "1 Jan 2021 is in week 53 of 2020");
    }

    fn geo() -> GridGeometry {
        GridGeometry {
            bounds: Bounds::new(10.0, 20.0, 360.0, 260.0),
            header_h: 30.0,
            names_h: 20.0,
            weeks_w: 25.0,
            number_h: 20.0,
            chip_h: 15.0,
        }
    }

    #[test]
    fn neighbouring_cells_share_their_edges() {
        let g = geo();
        for row in 0..WEEKS {
            for col in 0..7 {
                let c = g.cell(row, col);
                if col < 6 {
                    assert_eq!(c.x1, g.cell(row, col + 1).x0);
                }
                if row + 1 < WEEKS {
                    assert_eq!(c.y1, g.cell(row + 1, col).y0);
                }
            }
        }
        assert_eq!(g.cell(0, 0).x0, 35.0, "after the week-number column");
        assert_eq!(g.cell(0, 0).y0, 70.0, "below header and names");
        assert_eq!(g.cell(5, 6).x1, 360.0);
        assert_eq!(g.cell(5, 6).y1, 260.0);
    }

    #[test]
    fn hit_testing_finds_the_cell_and_nothing_outside() {
        let g = geo();
        for row in 0..WEEKS {
            for col in 0..7 {
                let c = g.cell(row, col);
                let (cx, cy) = ((c.x0 + c.x1) / 2.0, (c.y0 + c.y1) / 2.0);
                assert_eq!(g.cell_at(cx, cy), Some((row, col)));
                assert_eq!(g.cell_at(c.x0, c.y0), Some((row, col)), "top-left edge");
            }
        }
        assert_eq!(g.cell_at(20.0, 100.0), None, "week-number column");
        assert_eq!(g.cell_at(100.0, 60.0), None, "weekday names");
        assert_eq!(g.cell_at(100.0, 25.0), None, "header");
        assert_eq!(g.cell_at(360.0, 100.0), None, "right of the grid");
        assert_eq!(g.cell_at(100.0, 260.0), None, "below the grid");
        let (prev, next, title) = g.header();
        assert!(prev.contains(15.0, 25.0) && next.contains(355.0, 25.0));
        assert!(title.contains(185.0, 25.0));
        assert_eq!(prev.x1, title.x0);
        assert_eq!(title.x1, next.x0);
    }

    #[test]
    fn chips_fit_and_overflow_into_a_more_line() {
        let g = geo();
        let cell = Bounds::new(0.0, 0.0, 100.0, 80.0);
        // 80 px minus the 20 px number leaves room for four 15 px chips.
        assert_eq!(g.visible_chips(cell, 0), 0);
        assert_eq!(g.visible_chips(cell, 4), 4);
        assert_eq!(
            g.visible_chips(cell, 5),
            3,
            "three chips and a +2 more line"
        );
        assert_eq!(g.visible_chips(cell, 9), 3);
        let tiny = Bounds::new(0.0, 0.0, 100.0, 30.0);
        assert_eq!(
            g.visible_chips(tiny, 3),
            0,
            "only room for the +3 more line"
        );
        assert_eq!(g.chip(cell, 0).y0, 20.0);
        assert_eq!(g.chip(cell, 3).y1, 80.0);
        assert_eq!(g.chip_at(cell, 19.0), None, "the number line");
        assert_eq!(g.chip_at(cell, 20.0), Some(0));
        assert_eq!(g.chip_at(cell, 36.0), Some(1));
    }

    #[test]
    fn selection_follows_the_month_and_the_days_are_clamped() {
        let mut g = DateGrid::new(2026, 12).first_weekday(Weekday::Monday);
        assert_eq!(g.month(), (2026, 12));
        assert_eq!(g.selected(), d(2026, 12, 1));
        assert!(g.select(d(2027, 2, 14)));
        assert_eq!(
            g.month(),
            (2027, 2),
            "the shown month follows the selection"
        );
        assert!(!g.select(d(2027, 2, 14)));
        assert!(g.set_month(2026, 3));
        assert_eq!(
            g.selected(),
            d(2027, 2, 14),
            "showing a month keeps the day"
        );
        assert!(!g.set_month(2026, 3));
        assert!(g.set_today(d(2026, 12, 9)));
        assert!(!g.set_today(d(2026, 12, 9)));
        let mut items = BTreeMap::new();
        items.insert(
            d(2026, 12, 9),
            vec![DayItem {
                key: 1,
                text: "Dentist".into(),
                tone: Tone::Info,
            }],
        );
        assert!(g.set_items(items.clone()));
        assert!(!g.set_items(items));
        assert!(g.cell_label(d(2026, 12, 9)).ends_with("1 entry"));
    }
}
