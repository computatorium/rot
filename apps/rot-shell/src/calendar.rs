//! The month calendar that opens when the clock is clicked: pure month
//! layout (leap years, weekday of the first day) and the popup content.

use rot_ui::geom::{Bounds, snap};
use rot_ui::theme::Theme;
use rot_ui::{
    Align, Button, Container, Edge, Event, Id, KeyAction, KeyPress, Label, Layout, LookOverride,
    PaintCx, PopupContent, PopupResult, Space, Ui, Widget,
};
use rot_ui::{Constraint, MeasureCx, Measured};

use crate::config::WeekStart;

/// A calendar date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    pub day: u32,
}

pub fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(year) => 29,
        _ => 28,
    }
}

/// Weekday with Monday = 0 … Sunday = 6 (proleptic Gregorian calendar).
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    // Days since 1970-01-01 (a Thursday), Howard Hinnant's algorithm.
    let y = i64::from(if month <= 2 { year - 1 } else { year });
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (days + 3).rem_euclid(7) as u32
}

impl WeekStart {
    /// Column of the first day of the week, as a Monday-based weekday.
    pub fn offset(self) -> u32 {
        match self {
            WeekStart::Monday => 0,
            WeekStart::Saturday => 5,
            WeekStart::Sunday => 6,
        }
    }
}

/// The weeks of a month: seven cells per row, `None` outside the month.
pub fn month_grid(year: i32, month: u32, start: WeekStart) -> Vec<[Option<u32>; 7]> {
    let lead = (weekday(year, month, 1) + 7 - start.offset()) % 7;
    let n = days_in_month(year, month);
    let rows = (lead + n).div_ceil(7);
    let mut grid = vec![[None; 7]; rows as usize];
    for d in 1..=n {
        let cell = lead + d - 1;
        grid[(cell / 7) as usize][(cell % 7) as usize] = Some(d);
    }
    grid
}

/// The month `delta` months from `(year, month)`.
pub fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let idx = year * 12 + month as i32 - 1 + delta;
    (idx.div_euclid(12), idx.rem_euclid(12) as u32 + 1)
}

/// Today in the local time zone.
pub fn today() -> Date {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as libc::time_t);
    // SAFETY: `tm` is plain data that localtime_r fills.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return Date {
                year: 1970,
                month: 1,
                day: 1,
            };
        }
        tm
    };
    Date {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
    }
}

/// strftime of one broken-down field (`%B` month, `%a` weekday) in the
/// process locale, without time-zone effects.
fn strftime_field(fmt: &[u8], wday: i32, mon: i32) -> String {
    // SAFETY: `tm` is plain data; strftime writes at most `buf.len()`
    // bytes and `fmt` is NUL-terminated.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        tm.tm_wday = wday;
        tm.tm_mon = mon;
        tm.tm_mday = 1;
        let mut buf = [0u8; 64];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), fmt.as_ptr().cast(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

/// Two-character column headers, first column first.
fn weekday_headers(start: WeekStart) -> Vec<String> {
    (0..7)
        .map(|i| {
            let monday_based = (start.offset() + i) % 7;
            let sunday_based = (monday_based + 1) % 7;
            strftime_field(b"%a\0", sunday_based as i32, 0)
                .chars()
                .take(2)
                .collect()
        })
        .collect()
}

fn month_title(year: i32, month: u32) -> String {
    format!("{} {year}", strftime_field(b"%B\0", 0, month as i32 - 1))
}

// ── drawing ─────────────────────────────────────────────────────────────

/// The weekday header and the day cells; today is inverted.
struct Grid {
    year: i32,
    month: u32,
    start: WeekStart,
    today: Date,
}

impl Grid {
    fn cell(&self, cx_text: &mut rot_text::TextSystem, theme: &Theme, scale: f32) -> (f32, f32) {
        let style = theme.text_style(&theme.label);
        let w = cx_text.layout("00", style, None, scale).width();
        let h = cx_text.layout("Ag", style, None, scale).height();
        let m = &theme.metrics;
        (w.ceil() + 2.0 * m.sm, h.ceil() + 2.0 * m.xs)
    }
}

impl Widget for Grid {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let (cw, ch) = self.cell(cx.text, cx.theme, cx.scale);
        let rows = month_grid(self.year, self.month, self.start).len() as f32;
        Measured::from((7.0 * cw, (rows + 1.0) * ch))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let (cw, ch) = self.cell(cx.text, cx.theme, cx.scale);
        let theme = cx.theme;
        let c = &theme.tokens.colors;
        let style = theme.text_style(&theme.label);
        let b = cx.bounds;
        let scale = cx.scale;
        let put = |cx: &mut PaintCx<'_, '_>, col: usize, row: usize, s: &str, fg, bg| {
            let cell = Bounds::new(
                b.x0 + col as f32 * cw,
                b.y0 + row as f32 * ch,
                b.x0 + (col + 1) as f32 * cw,
                b.y0 + (row + 1) as f32 * ch,
            );
            if let Some(bg) = bg {
                cx.painter.fill(snap(cell, scale), bg);
            }
            let lay = cx.text.layout(s, style, None, scale);
            let x = cell.x0 + (cw - lay.width()) / 2.0;
            let y = cell.y0 + (ch - lay.height()) / 2.0;
            cx.painter
                .text(cx.text, &lay, (x * scale).round(), (y * scale).round(), fg);
        };
        for (col, name) in weekday_headers(self.start).iter().enumerate() {
            put(cx, col, 0, name, c.muted, None);
        }
        let is_today_month = (self.year, self.month) == (self.today.year, self.today.month);
        for (row, week) in month_grid(self.year, self.month, self.start)
            .iter()
            .enumerate()
        {
            for (col, day) in week.iter().enumerate() {
                let Some(d) = day else { continue };
                if is_today_month && *d == self.today.day {
                    put(
                        cx,
                        col,
                        row + 1,
                        &d.to_string(),
                        c.selection_text,
                        Some(c.selection),
                    );
                } else {
                    put(cx, col, row + 1, &d.to_string(), c.text, None);
                }
            }
        }
    }

    fn invalidate(&mut self) {}
}

// ── the popup ───────────────────────────────────────────────────────────

/// Popup content: previous / next buttons around the month title, then
/// the grid. Esc closes (the platform maps `Cancel` to a dismissal).
pub struct CalendarPopup {
    year: i32,
    month: u32,
    start: WeekStart,
    today: Date,
    prev: Option<Id<Button>>,
    next: Option<Id<Button>>,
    title: Option<Id<Label>>,
    grid: Option<Id<Grid>>,
}

impl CalendarPopup {
    pub fn boxed(start: WeekStart) -> Box<dyn PopupContent> {
        let today = today();
        Box::new(CalendarPopup {
            year: today.year,
            month: today.month,
            start,
            today,
            prev: None,
            next: None,
            title: None,
            grid: None,
        })
    }

    fn go(&mut self, ui: &mut Ui, delta: i32) {
        (self.year, self.month) = shift_month(self.year, self.month, delta);
        self.refresh(ui);
    }

    fn refresh(&mut self, ui: &mut Ui) {
        let title = month_title(self.year, self.month);
        if let Some(l) = self.title.and_then(|t| ui.get_mut(t)) {
            l.set_text(title);
        }
        if let Some(g) = self.grid.and_then(|g| ui.get_mut(g)) {
            g.year = self.year;
            g.month = self.month;
        }
    }
}

impl PopupContent for CalendarPopup {
    fn build(&mut self, ui: &mut Ui) {
        let root = ui.root();
        ui.set_layout(root, Layout::column().pad(Space::Sm).gap(Space::Xs));
        ui.set_look(
            root,
            LookOverride {
                edge: Some(Edge::Border),
                ..LookOverride::default()
            },
        );
        let head = ui.add(
            root,
            Container::new(),
            Layout::row().gap(Space::Xs).align_self(Align::Stretch),
        );
        self.prev = Some(ui.add(head, Button::new("<"), Layout::default()));
        self.title = Some(ui.add(
            head,
            Label::new(month_title(self.year, self.month)).align(rot_text::Align::Center),
            Layout::default().grow(1.0),
        ));
        self.next = Some(ui.add(head, Button::new(">"), Layout::default()));
        self.grid = Some(ui.add(
            root,
            Grid {
                year: self.year,
                month: self.month,
                start: self.start,
                today: self.today,
            },
            Layout::default(),
        ));
    }

    fn event(&mut self, ui: &mut Ui, e: Event) -> Option<PopupResult> {
        let Event::Clicked(w) = e else { return None };
        let is = |id: Option<Id<Button>>| id.is_some_and(|i| i.id() == w);
        if is(self.prev) {
            self.go(ui, -1);
        } else if is(self.next) {
            self.go(ui, 1);
        }
        None
    }

    fn key(&mut self, ui: &mut Ui, k: &KeyPress) -> KeyAction {
        use rot_ui::Key;
        match k.key {
            Key::Escape => KeyAction::Close(PopupResult::Dismissed),
            Key::PageUp => {
                self.go(ui, -1);
                KeyAction::Used
            }
            Key::PageDown => {
                self.go(ui, 1);
                KeyAction::Used
            }
            _ => KeyAction::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_years_follow_the_gregorian_rule() {
        for (y, leap) in [
            (2000, true),
            (1900, false),
            (2024, true),
            (2023, false),
            (2100, false),
        ] {
            assert_eq!(is_leap(y), leap, "{y}");
        }
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn weekdays_are_known_dates() {
        // Monday = 0.
        assert_eq!(weekday(1970, 1, 1), 3); // Thursday
        assert_eq!(weekday(2000, 1, 1), 5); // Saturday
        assert_eq!(weekday(2024, 2, 29), 3); // Thursday
        assert_eq!(weekday(2026, 12, 9), 2); // Wednesday
        assert_eq!(weekday(1900, 3, 1), 3); // Thursday
        assert_eq!(weekday(2100, 1, 1), 4); // Friday
    }

    #[test]
    fn february_2024_starts_on_thursday_and_fills_five_rows() {
        let g = month_grid(2024, 2, WeekStart::Monday);
        assert_eq!(g.len(), 5);
        assert_eq!(g[0], [None, None, None, Some(1), Some(2), Some(3), Some(4)]);
        assert_eq!(g[4][3], Some(29));
        assert_eq!(g[4][4], None);
        // The same month with Sunday first: Thursday is column 4.
        let g = month_grid(2024, 2, WeekStart::Sunday);
        assert_eq!(g[0], [None, None, None, None, Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn a_28_day_february_starting_on_the_first_column_is_four_rows() {
        // February 2021 starts on a Monday.
        let g = month_grid(2021, 2, WeekStart::Monday);
        assert_eq!(g.len(), 4);
        assert_eq!(g[0][0], Some(1));
        assert_eq!(g[3][6], Some(28));
    }

    #[test]
    fn a_month_can_need_six_rows() {
        // August 2026 starts on a Saturday and has 31 days.
        let g = month_grid(2026, 8, WeekStart::Monday);
        assert_eq!(g.len(), 6);
        let days: u32 = g.iter().flatten().flatten().sum();
        assert_eq!(days, 31 * 32 / 2);
    }

    #[test]
    fn every_day_appears_exactly_once_in_order() {
        for (y, m) in [(2024, 2), (2023, 2), (2026, 12), (1999, 1)] {
            for start in [WeekStart::Monday, WeekStart::Sunday, WeekStart::Saturday] {
                let flat: Vec<u32> = month_grid(y, m, start)
                    .iter()
                    .flatten()
                    .flatten()
                    .copied()
                    .collect();
                assert_eq!(flat, (1..=days_in_month(y, m)).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn months_shift_across_year_boundaries() {
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 6, 0), (2026, 6));
        assert_eq!(shift_month(2026, 3, -15), (2024, 12));
        assert_eq!(shift_month(2026, 3, 24), (2028, 3));
    }
}
