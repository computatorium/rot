use jiff::civil::{Date, DateTime};
use rot_core::locale::{self, CivilDate, Weekday};
use rot_ui::{
    Bounds, CanvasDelegate, Cx, Event, Input, Metrics, PaintCx, Point, Rgba, TextRole, Tone,
};

use crate::model::{Occ, Status, midnight, plus_days};

pub const SNAP_MIN: i64 = 15;
pub const ACT_DONE: usize = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Create {
        start: DateTime,
        end: DateTime,
    },
    Open(usize),
    Shift {
        occ: usize,
        minutes: i64,
        resize: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Create {
        day: usize,
        anchor: i64,
        cur: i64,
    },
    Move {
        occ: usize,
        grab: i64,
        from_day: usize,
        day: usize,
        cur: i64,
    },
    Resize {
        occ: usize,
        cur: i64,
    },
    Strip(usize),
}

#[derive(Clone, Debug)]
struct Seg {
    occ: usize,
    day: usize,
    y0: i64,
    y1: i64,
    col: usize,
    cols: usize,
}

#[derive(Clone, Debug)]
struct Strip {
    occ: usize,
    first: usize,
    last: usize,
    row: usize,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub occ: Occ,
    pub color: Rgba,
}

pub struct Data {
    pub days: Vec<Date>,
    pub entries: Vec<Entry>,
    pub today: Date,
    pub now: DateTime,
    pub selected: Date,
    pub metrics: Metrics,
    pub default_min: i64,
}

pub struct TimeGrid {
    days: Vec<Date>,
    entries: Vec<Entry>,
    segs: Vec<Seg>,
    strips: Vec<Strip>,
    strip_rows: usize,
    today: Date,
    now: DateTime,
    selected: Date,
    m: Option<Metrics>,
    width: f32,
    drag: Option<Drag>,
    moved: bool,
    pub action: Option<Action>,
    pub selected_day: Option<usize>,
    scroll_to: Option<f32>,
    default_min: i64,
}

fn minutes_of(dt: DateTime) -> i64 {
    i64::from(dt.hour()) * 60 + i64::from(dt.minute())
}

impl TimeGrid {
    pub fn new(today: Date) -> TimeGrid {
        TimeGrid {
            days: Vec::new(),
            entries: Vec::new(),
            segs: Vec::new(),
            strips: Vec::new(),
            strip_rows: 0,
            today,
            now: midnight(today),
            selected: today,
            m: None,
            width: 0.0,
            drag: None,
            moved: false,
            action: None,
            selected_day: None,
            scroll_to: None,
            default_min: 60,
        }
    }

    pub fn set_data(&mut self, data: Data) {
        self.days = data.days;
        self.entries = data.entries;
        self.today = data.today;
        self.now = data.now;
        self.selected = data.selected;
        self.m = Some(data.metrics);
        self.default_min = data.default_min;
        self.layout();
    }

    pub fn scroll_to_hour(&mut self, hour: u8) {
        let h = self.m.map_or(0.0, |m| m.control_h * 2.0);
        let top = self.top();
        self.scroll_to = Some(top + h * f32::from(hour));
    }

    fn header_h(&self) -> f32 {
        self.m.map_or(0.0, |m| m.control_h)
    }

    fn strip_h(&self) -> f32 {
        self.m.map_or(0.0, |m| m.chip_h)
    }

    fn hour_h(&self) -> f32 {
        self.m.map_or(1.0, |m| m.control_h * 2.0)
    }

    fn gutter(&self) -> f32 {
        self.m.map_or(0.0, |m| m.control_h * 3.0)
    }

    fn top(&self) -> f32 {
        self.header_h() + self.strip_h() * self.strip_rows as f32 + self.m.map_or(0.0, |m| m.xs)
    }

    fn col_w(&self) -> f32 {
        (self.width - self.gutter()).max(1.0) / self.days.len().max(1) as f32
    }

    fn layout(&mut self) {
        self.segs.clear();
        self.strips.clear();
        let n = self.days.len();
        let mut rows: Vec<Vec<(usize, usize)>> = Vec::new();
        let mut timed: Vec<Seg> = Vec::new();
        let mut order: Vec<usize> = (0..self.entries.len()).collect();
        order.sort_by_key(|i| self.entries.get(*i).map(|e| (e.occ.start, e.occ.end)));
        for i in order {
            let Some(e) = self.entries.get(i) else {
                continue;
            };
            let o = &e.occ;
            let (first, last) = (o.first_day(), o.last_day());
            let a = self.days.iter().position(|d| *d >= first);
            let b = self.days.iter().rposition(|d| *d <= last);
            let (Some(a), Some(b)) = (a, b) else { continue };
            if a > b || n == 0 {
                continue;
            }
            if o.all_day {
                let row = rows
                    .iter()
                    .position(|r| r.iter().all(|(s, e)| *e < a || *s > b))
                    .unwrap_or(rows.len());
                if row == rows.len() {
                    rows.push(Vec::new());
                }
                if let Some(r) = rows.get_mut(row) {
                    r.push((a, b));
                }
                self.strips.push(Strip {
                    occ: i,
                    first: a,
                    last: b,
                    row,
                });
                continue;
            }
            for day in a..=b {
                let Some(d) = self.days.get(day) else {
                    continue;
                };
                let d0 = midnight(*d);
                let d1 = midnight(plus_days(*d, 1));
                let s = o.start.max(d0);
                let en = o.end.min(d1).max(s);
                let y0 = if o.start >= d0 { minutes_of(s) } else { 0 };
                let y1 = if o.end >= d1 { 1440 } else { minutes_of(en) };
                timed.push(Seg {
                    occ: i,
                    day,
                    y0,
                    y1: y1.max(y0 + 20),
                    col: 0,
                    cols: 1,
                });
            }
        }
        self.strip_rows = rows.len();
        timed.sort_by_key(|s| (s.day, s.y0, s.y1));
        let mut start = 0;
        while start < timed.len() {
            let day = timed.get(start).map_or(0, |s| s.day);
            let mut end = start;
            let mut reach = 0;
            while let Some(s) = timed.get(end) {
                if s.day != day || (end > start && s.y0 >= reach) {
                    break;
                }
                reach = reach.max(s.y1);
                end += 1;
            }
            let mut cols: Vec<i64> = Vec::new();
            for k in start..end {
                let Some(s) = timed.get(k) else { continue };
                let (y0, y1) = (s.y0, s.y1);
                let col = cols.iter().position(|c| *c <= y0).unwrap_or(cols.len());
                if col == cols.len() {
                    cols.push(y1);
                } else if let Some(c) = cols.get_mut(col) {
                    *c = y1;
                }
                if let Some(s) = timed.get_mut(k) {
                    s.col = col;
                }
            }
            for k in start..end {
                if let Some(s) = timed.get_mut(k) {
                    s.cols = cols.len();
                }
            }
            start = end.max(start + 1);
        }
        self.segs = timed;
    }

    fn seg_bounds(&self, s: &Seg) -> Bounds {
        let (cw, hh, top) = (self.col_w(), self.hour_h(), self.top());
        let x0 = self.gutter() + cw * s.day as f32;
        let w = cw / s.cols.max(1) as f32;
        let pad = self.m.map_or(0.0, |m| m.xs / 2.0);
        Bounds::new(
            x0 + w * s.col as f32 + pad,
            top + hh * s.y0 as f32 / 60.0 + pad,
            x0 + w * (s.col + 1) as f32 - pad,
            top + hh * s.y1 as f32 / 60.0 - pad,
        )
    }

    fn strip_bounds(&self, s: &Strip) -> Bounds {
        let (cw, sh) = (self.col_w(), self.strip_h());
        let y = self.header_h() + sh * s.row as f32;
        let pad = self.m.map_or(0.0, |m| m.xs / 2.0);
        Bounds::new(
            self.gutter() + cw * s.first as f32 + pad,
            y + pad,
            self.gutter() + cw * (s.last + 1) as f32 - pad,
            y + sh - pad,
        )
    }

    fn slot_at(&self, at: Point) -> Option<(usize, i64)> {
        if at.y < self.top() || at.x < self.gutter() {
            return None;
        }
        let day = ((at.x - self.gutter()) / self.col_w()) as usize;
        if day >= self.days.len() {
            return None;
        }
        let min = ((at.y - self.top()) / self.hour_h() * 60.0) as i64;
        Some((day, (min / SNAP_MIN * SNAP_MIN).clamp(0, 1440 - SNAP_MIN)))
    }

    fn at_time(&self, day: usize, min: i64) -> Option<DateTime> {
        let d = self.days.get(day)?;
        midnight(*d)
            .checked_add(jiff::SignedDuration::from_secs(min * 60))
            .ok()
    }

    fn hit(&self, at: Point) -> Option<(usize, bool, bool)> {
        for s in &self.strips {
            if self.strip_bounds(s).contains(at.x, at.y) {
                return Some((s.occ, false, true));
            }
        }
        for s in self.segs.iter().rev() {
            let b = self.seg_bounds(s);
            if b.contains(at.x, at.y) {
                let edge = self.m.map_or(2.0, |m| m.sm);
                return Some((s.occ, at.y >= b.y1 - edge, false));
            }
        }
        None
    }

    fn finish(&mut self, cx: &mut Cx<'_>) {
        let Some(d) = self.drag.take() else { return };
        let moved = self.moved;
        self.moved = false;
        match d {
            Drag::Create { day, anchor, cur } if moved => {
                let (a, b) = (anchor.min(cur), anchor.max(cur) + SNAP_MIN);
                if let (Some(s), Some(e)) = (self.at_time(day, a), self.at_time(day, b.min(1440))) {
                    self.action = Some(Action::Create { start: s, end: e });
                }
            }
            Drag::Move {
                occ,
                grab,
                from_day,
                day,
                cur,
            } if moved => {
                let minutes = (cur - grab) + (day as i64 - from_day as i64) * 1440;
                let start_min = self.entries.get(occ).map_or(0, |e| minutes_of(e.occ.start));
                let _ = start_min;
                self.action = Some(Action::Shift {
                    occ,
                    minutes,
                    resize: false,
                });
            }
            Drag::Resize { occ, cur } if moved => {
                let end = self
                    .segs
                    .iter()
                    .filter(|s| s.occ == occ)
                    .map(|s| s.y1)
                    .max()
                    .unwrap_or(cur);
                self.action = Some(Action::Shift {
                    occ,
                    minutes: cur - end,
                    resize: true,
                });
            }
            Drag::Move { occ, .. } | Drag::Strip(occ) => self.action = Some(Action::Open(occ)),
            Drag::Resize { occ, .. } => self.action = Some(Action::Open(occ)),
            Drag::Create { .. } => {}
        }
        if self.action.is_some() {
            cx.emit(Event::Activated(cx.id, ACT_DONE));
        }
        cx.repaint();
    }
}

fn pick_text(bg: Rgba, a: Rgba, b: Rgba) -> Rgba {
    if bg.contrast(&a) >= bg.contrast(&b) {
        a
    } else {
        b
    }
}

fn alpha(c: Rgba, a: u8) -> Rgba {
    Rgba { a, ..c }
}

impl CanvasDelegate for TimeGrid {
    fn content_size(&mut self, viewport: (f32, f32)) -> (f32, f32) {
        self.width = viewport.0;
        (viewport.0, self.top() + self.hour_h() * 24.0)
    }

    fn anchor(&mut self) -> Option<(Point, Point)> {
        self.scroll_to
            .take()
            .map(|y| (Point::new(0.0, 0.0), Point::new(0.0, y)))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>, offset: (f32, f32)) {
        self.width = cx.bounds.w();
        let m = cx.theme.metrics;
        self.m = Some(m);
        let colors = cx.theme.tokens.colors.clone();
        let origin = (cx.bounds.x0 - offset.0, cx.bounds.y0 - offset.1);
        let scale = cx.scale;
        let clip = cx.painter.clip();
        let to_px = |b: Bounds| rot_base::snap(b.translate(origin.0, origin.1), scale);
        let line = rot_base::line_px(m.border, scale);
        let (cw, hh, top, gutter) = (self.col_w(), self.hour_h(), self.top(), self.gutter());
        let n = self.days.len();
        let total_h = top + hh * 24.0;
        let bg = colors.surface;
        let day_tint = if cx.focused && cx.window_focused {
            cx.theme.tokens.selection_soft
        } else {
            cx.theme.tokens.selection_quiet
        };

        cx.painter
            .fill(to_px(Bounds::new(0.0, 0.0, self.width, total_h)), bg);
        for (i, d) in self.days.iter().enumerate() {
            let x0 = gutter + cw * i as f32;
            let col = Bounds::new(x0, 0.0, x0 + cw, total_h);
            if *d == self.selected {
                cx.painter.fill(to_px(col), day_tint);
            }
            let mut v = to_px(Bounds::new(x0, 0.0, x0, total_h));
            v.x1 = v.x0 + line;
            cx.painter.fill(v, colors.separator);
            let civil = CivilDate::from(*d);
            let wd = locale::weekday_name(civil.weekday(), true);
            let label = format!("{wd} {}", d.day());
            let style = cx.theme.role_style(TextRole::Strong).clone();
            let l = cx.text.layout(&label, &style, None, scale);
            let tone = if *d == self.today {
                colors.accent
            } else {
                colors.text
            };
            let lx = x0 + (cw - l.width()).max(0.0) / 2.0;
            let p = to_px(Bounds::new(lx, m.xs, lx + l.width(), m.xs + l.height()));
            cx.painter.text(cx.text, &l, p.x0 as f32, p.y0 as f32, tone);
        }
        let mut hl = to_px(Bounds::new(0.0, top, self.width, top));
        hl.y1 = hl.y0 + line;
        cx.painter.fill(hl, colors.separator);
        for h in 0..24 {
            let y = top + hh * f32::from(h);
            let mut r = to_px(Bounds::new(gutter, y, self.width, y));
            r.y1 = r.y0 + line;
            cx.painter.fill(r, colors.separator);
            if h > 0 {
                let label = locale::format_time(h, 0, None);
                let style = cx.theme.role_style(TextRole::Caption).clone();
                let l = cx.text.layout(&label, &style, None, scale);
                let p = to_px(Bounds::new(
                    m.xs,
                    y + m.xs,
                    m.xs + l.width(),
                    y + m.xs + l.height(),
                ));
                cx.painter
                    .text(cx.text, &l, p.x0 as f32, p.y0 as f32, colors.muted);
            }
        }
        let caption = cx.theme.role_style(TextRole::Caption).clone();
        let body = cx.theme.role_style(TextRole::Body).clone();
        let draw_block = |cx: &mut PaintCx<'_, '_>, b: Bounds, e: &Entry, show_time: bool| {
            let r = to_px(b);
            cx.painter.set_clip(clip.intersect(&r));
            let faded = e.occ.status != Status::Confirmed;
            cx.painter
                .fill(r, if faded { alpha(e.color, 150) } else { e.color });
            let fg = pick_text(e.color, colors.text, colors.background);
            let text = if show_time && !e.occ.all_day {
                format!(
                    "{} {}",
                    locale::format_time(
                        e.occ.start.hour().unsigned_abs(),
                        e.occ.start.minute().unsigned_abs(),
                        None
                    ),
                    e.occ.summary
                )
            } else {
                e.occ.summary.clone()
            };
            let l = cx
                .text
                .layout(&text, if show_time { &body } else { &caption }, None, scale);
            let p = to_px(Bounds::new(
                b.x0 + m.xs,
                b.y0 + m.xs / 2.0,
                b.x0 + m.xs + l.width(),
                b.y0 + m.xs / 2.0 + l.height(),
            ));
            cx.painter.text(cx.text, &l, p.x0 as f32, p.y0 as f32, fg);
            cx.painter.set_clip(clip);
        };
        for s in &self.strips {
            if let Some(e) = self.entries.get(s.occ) {
                draw_block(cx, self.strip_bounds(s), e, false);
            }
        }
        for s in &self.segs {
            if let Some(e) = self.entries.get(s.occ) {
                draw_block(cx, self.seg_bounds(s), e, true);
            }
        }
        if let Some(i) = self.days.iter().position(|d| *d == self.today)
            && n > 0
        {
            let y = top + hh * minutes_of(self.now) as f32 / 60.0;
            let x0 = gutter + cw * i as f32;
            let mut r = to_px(Bounds::new(x0, y, x0 + cw, y));
            r.y1 = r.y0 + line * 2;
            cx.painter.fill(r, colors.urgent);
        }
        let ghost = match self.drag {
            Some(Drag::Create { day, anchor, cur }) if self.moved => {
                let (a, b) = (anchor.min(cur), anchor.max(cur) + SNAP_MIN);
                Some((day, a, b.min(1440)))
            }
            Some(Drag::Move {
                occ,
                grab,
                from_day,
                day,
                cur,
            }) if self.moved => self.segs.iter().find(|s| s.occ == occ).map(|s| {
                let span = s.y1 - s.y0;
                let start = (cur - grab + s.y0).clamp(0, 1440 - span.min(1440));
                let _ = from_day;
                (day, start, start + span)
            }),
            Some(Drag::Resize { occ, cur }) if self.moved => self
                .segs
                .iter()
                .find(|s| s.occ == occ)
                .map(|s| (s.day, s.y0, (cur + SNAP_MIN).max(s.y0 + SNAP_MIN))),
            _ => None,
        };
        if let Some((day, a, b)) = ghost {
            let x0 = gutter + cw * day as f32;
            let r = to_px(Bounds::new(
                x0,
                top + hh * a as f32 / 60.0,
                x0 + cw,
                top + hh * b as f32 / 60.0,
            ));
            cx.painter.fill(r, alpha(colors.accent, 90));
            cx.painter.frame(r, line, colors.accent);
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input, at: Option<Point>) -> bool {
        match ev {
            Input::Press {
                button: rot_ui::BUTTON_LEFT,
                count,
                ..
            } => {
                let Some(at) = at else { return false };
                let col = if at.x >= self.gutter() {
                    Some(((at.x - self.gutter()) / self.col_w()) as usize)
                } else {
                    None
                };
                if let Some(c) = col.filter(|c| *c < self.days.len()) {
                    self.selected_day = Some(c);
                    cx.emit(Event::SelectionChanged(cx.id, c));
                }
                self.moved = false;
                if let Some((occ, edge, strip)) = self.hit(at) {
                    let start_day = self.segs.iter().find(|s| s.occ == occ).map_or(0, |s| s.day);
                    let slot = self.slot_at(at);
                    self.drag = Some(if strip {
                        Drag::Strip(occ)
                    } else if edge {
                        Drag::Resize {
                            occ,
                            cur: slot.map_or(0, |s| s.1),
                        }
                    } else {
                        Drag::Move {
                            occ,
                            grab: slot.map_or(0, |s| s.1),
                            from_day: slot.map_or(start_day, |s| s.0),
                            day: slot.map_or(start_day, |s| s.0),
                            cur: slot.map_or(0, |s| s.1),
                        }
                    });
                    return true;
                }
                if let Some((day, min)) = self.slot_at(at) {
                    if *count >= 2 {
                        let end_min = (min + self.default_min).min(1440);
                        if let (Some(s), Some(e)) =
                            (self.at_time(day, min), self.at_time(day, end_min))
                        {
                            self.action = Some(Action::Create { start: s, end: e });
                            cx.emit(Event::Activated(cx.id, ACT_DONE));
                        }
                        return true;
                    }
                    self.drag = Some(Drag::Create {
                        day,
                        anchor: min,
                        cur: min,
                    });
                    return true;
                }
                false
            }
            Input::PointerMove { .. } if self.drag.is_some() => {
                let Some(at) = at else { return true };
                if let Some((day, min)) = self.slot_at(at) {
                    self.drag = match self.drag {
                        Some(Drag::Create { day: d, anchor, .. }) => {
                            let moved = day != d || min != anchor;
                            self.moved |= moved;
                            Some(Drag::Create {
                                day: d,
                                anchor,
                                cur: min,
                            })
                        }
                        Some(Drag::Move {
                            occ,
                            grab,
                            from_day,
                            day: d,
                            cur,
                        }) => {
                            self.moved |= day != d || min != cur;
                            Some(Drag::Move {
                                occ,
                                grab,
                                from_day,
                                day,
                                cur: min,
                            })
                        }
                        Some(Drag::Resize { occ, cur }) => {
                            self.moved |= min != cur;
                            Some(Drag::Resize { occ, cur: min })
                        }
                        other => other,
                    };
                    cx.repaint();
                }
                true
            }
            Input::Release {
                button: rot_ui::BUTTON_LEFT,
                ..
            } if self.drag.is_some() => {
                self.finish(cx);
                true
            }
            _ => false,
        }
    }
}

pub fn tone_of(index: usize) -> Tone {
    [
        Tone::Accent,
        Tone::Success,
        Tone::Warning,
        Tone::Info,
        Tone::Urgent,
    ]
    .get(index % 5)
    .copied()
    .unwrap_or(Tone::Accent)
}

pub fn first_of_week(d: Date, first: Weekday) -> Date {
    let c = CivilDate::from(d).week_start(first);
    Date::from(c)
}
