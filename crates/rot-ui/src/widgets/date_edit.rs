//! Date and time entry: [`DateEdit`] (text in the locale's short format
//! plus a pop-up month) and [`TimeEdit`] (hour, minute, second and AM/PM
//! segments).

use crate::widget::{Constraint, MeasureCx, Measured};
use std::ops::Range;
use std::time::{Duration, Instant};

use rot_core::locale::{self, CivilDate, DateStyle};
use rot_text::TextLayout;

use crate::geom::{Bounds, PxRect, px, snap};
use crate::layout::Layout;
use crate::popup::{PopupContent, PopupResult, PopupSpec};
use crate::ui::Ui;
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Event, ImeState, Input, Key, PaintCx, Role, Widget,
};

use super::{DateGrid, TextInput, baseline_origin, control_frame};

// ---------------------------------------------------------------------
// DateEdit
// ---------------------------------------------------------------------

/// The pop-up of a [`DateEdit`]: a compact month; a click or Enter on a
/// day chooses it.
struct DatePopup {
    value: CivilDate,
    today: CivilDate,
    grid: Option<crate::Id<DateGrid>>,
}

impl PopupContent for DatePopup {
    fn build(&mut self, ui: &mut Ui) {
        let root = ui.root();
        let mut g = DateGrid::new(self.value.year(), self.value.month())
            .compact(true)
            .header(true)
            .activate_on_click(true);
        g.select(self.value);
        g.set_today(self.today);
        let id = ui.add(root, g, Layout::default().grow(1.0));
        ui.set_focus(Some(id.id()));
        self.grid = Some(id);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) -> Option<PopupResult> {
        match e {
            Event::Activated(w, _) if self.grid.is_some_and(|g| w == g) => {
                let d = ui.get(self.grid?)?.selected();
                Some(PopupResult::Chosen(vec![
                    d.year() as usize,
                    usize::from(d.month()),
                    usize::from(d.day()),
                ]))
            }
            _ => None,
        }
    }
}

/// A click right after the pop-up went away is the click that dismissed it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

/// A date field: type a date in the locale's order (`12/09/2026`,
/// `09.12.2026`; ISO also works), Up/Down change the day, PageUp/PageDown
/// the month, and the ▾ button (or Alt+Down, F4) opens a month to pick
/// from. Typed text applies on Enter or when the field loses focus (an
/// unreadable date goes back to the last good one). Emits
/// [`Event::Changed`] when the date changes and [`Event::Submitted`] on
/// Enter.
pub struct DateEdit {
    value: CivilDate,
    input: TextInput,
    open: bool,
    dismissed: Option<Instant>,
    over_button: bool,
}

impl DateEdit {
    pub fn new(value: CivilDate) -> DateEdit {
        DateEdit {
            input: TextInput::new().with_value(Self::text_of(value)),
            value,
            open: false,
            dismissed: None,
            over_button: false,
        }
    }

    fn text_of(d: CivilDate) -> String {
        locale::format_date(d, DateStyle::Short)
    }

    pub fn value(&self) -> CivilDate {
        self.value
    }

    /// True if it changed.
    pub fn set_value(&mut self, d: CivilDate) -> bool {
        let changed = d != self.value;
        self.value = d;
        self.input.set_value(Self::text_of(d));
        changed
    }

    /// The ▾ button: a square at the right end (logical).
    fn button(b: Bounds) -> Bounds {
        Bounds::new((b.x1 - b.h()).max(b.x0), b.y0, b.x1, b.y1)
    }

    fn typed_is_current(&self) -> bool {
        self.input.value() == Self::text_of(self.value)
    }

    /// Take the typed text as the value (or restore the last good one).
    fn commit(&mut self, cx: &mut Cx<'_>) {
        if !self.typed_is_current() {
            match locale::locale().parse_date(self.input.value()) {
                Some(d) if d != self.value => {
                    self.value = d;
                    cx.emit(Event::Changed(cx.id));
                }
                _ => {}
            }
            self.input.set_value(Self::text_of(self.value));
        }
        cx.repaint();
    }

    fn step(&mut self, cx: &mut Cx<'_>, days: i64, months: i32) {
        self.commit(cx);
        let d = if months != 0 {
            self.value.add_months(months)
        } else {
            self.value.add_days(days)
        };
        if d != self.value {
            self.value = d;
            self.input.set_value(Self::text_of(d));
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        self.commit(cx);
        self.open = true;
        let content = DatePopup {
            value: self.value,
            today: CivilDate::today(),
            grid: None,
        };
        let mut spec = PopupSpec::below(cx.bounds, Box::new(content));
        spec.min_width = cx.bounds.w();
        cx.open_popup(spec);
        cx.repaint();
    }
}

impl Widget for DateEdit {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.input);
        let st = cx.theme.text_style(&look);
        // The widest short date of a year: 28 December of a late year.
        let sample = Self::text_of(CivilDate::new(2088, 12, 28).unwrap_or(self.value));
        let w = cx
            .text
            .layout_cached(&sample, st, None, cx.scale)
            .width()
            .ceil();
        let h = cx.theme.metrics.control_h;
        Measured::from((w + 2.0 * look.pad_x + h + h * 0.5, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let (b, focused, hovered) = (cx.bounds, cx.focused, cx.hovered);
        self.input.reserve_right = b.h();
        cx.part(b, focused, hovered, |p| self.input.paint(p));
        // The ▾ button inside the field's frame.
        let btn = cx.look(&cx.theme.button);
        let bevel = cx.line(cx.theme.metrics.bevel);
        let r = snap(Self::button(b), cx.scale).inset(bevel);
        let bg = if self.open {
            btn.bg_pressed
        } else if self.over_button {
            btn.bg_hover
        } else {
            btn.bg
        };
        if let Some(bg) = bg {
            cx.painter.fill(r, bg);
        }
        cx.painter
            .bevel(r, bevel, !self.open, btn.bevel_light, btn.bevel_dark);
        let (w, h) = (r.w() as f32, r.h() as f32);
        let a = (w.min(h) * 0.22).max(2.0);
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(w / 2.0 - a, h / 2.0 - a * 0.5);
        pb.line_to(w / 2.0 + a, h / 2.0 - a * 0.5);
        pb.line_to(w / 2.0, h / 2.0 + a * 0.5);
        pb.close();
        if let Some(p) = pb.finish() {
            cx.painter.path(r, &p, btn.fg, None);
        }
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let b = cx.bounds;
        match ev {
            Input::PointerMove { x, y } => {
                let over = Self::button(b).contains(*x, *y);
                if over != self.over_button {
                    self.over_button = over;
                    cx.repaint();
                }
                self.forward(cx, ev)
            }
            Input::PointerLeave => {
                if self.over_button {
                    self.over_button = false;
                    cx.repaint();
                }
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } if Self::button(b).contains(*x, *y) => {
                cx.request_focus();
                let again = self.dismissed.is_some_and(|t| t.elapsed() < REOPEN_GUARD);
                if !self.open && !again {
                    self.open(cx);
                }
                true
            }
            Input::Popup(r) => {
                self.open = false;
                match r {
                    PopupResult::Chosen(v) => {
                        let picked = match v[..] {
                            [y, m, d] => i32::try_from(y).ok().and_then(|y| {
                                CivilDate::new(y, u8::try_from(m).ok()?, u8::try_from(d).ok()?)
                            }),
                            _ => None,
                        };
                        if let Some(d) = picked
                            && d != self.value
                        {
                            self.value = d;
                            cx.emit(Event::Changed(cx.id));
                        }
                        self.input.set_value(Self::text_of(self.value));
                    }
                    _ => self.dismissed = Some(Instant::now()),
                }
                cx.repaint();
                true
            }
            Input::Key(k) if !k.mods.ctrl => {
                let alt_down = k.key == Key::Down && k.mods.alt;
                if alt_down || k.key == Key::F(4) {
                    if !self.open {
                        self.open(cx);
                    }
                    return true;
                }
                if k.mods.alt {
                    return false;
                }
                match k.key {
                    Key::Up => self.step(cx, 1, 0),
                    Key::Down => self.step(cx, -1, 0),
                    Key::PageUp => self.step(cx, 0, 1),
                    Key::PageDown => self.step(cx, 0, -1),
                    Key::Enter => {
                        self.commit(cx);
                        cx.emit(Event::Submitted(cx.id));
                    }
                    Key::Escape if !self.typed_is_current() => {
                        self.input.set_value(Self::text_of(self.value));
                        cx.repaint();
                    }
                    _ => return self.forward(cx, ev),
                }
                true
            }
            Input::FocusOut => {
                self.commit(cx);
                self.forward(cx, ev)
            }
            _ => self.forward(cx, ev),
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        if self.over_button {
            CursorShape::Pointer
        } else {
            CursorShape::Text
        }
    }

    fn invalidate(&mut self) {
        self.input.invalidate();
    }

    fn access(&self) -> Access {
        Access {
            role: Role::ComboBox,
            label: Some("Date".into()),
            value: Some(locale::format_date(self.value, DateStyle::Long)),
            ..Access::default()
        }
    }

    fn ime(&self) -> Option<ImeState> {
        self.input.ime()
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        Some(crate::dialog::Value::Text(self.value.to_string()))
    }
}

impl DateEdit {
    /// Give the embedded text field the input; its own events are only
    /// typing, which the date editor applies on Enter or focus loss.
    fn forward(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let (focused, hovered, b) = (cx.focused, cx.hovered, cx.bounds);
        let (used, _typing) = cx.part(b, focused, hovered, |p| self.input.input(p, ev));
        used
    }
}

// ---------------------------------------------------------------------
// TimeEdit
// ---------------------------------------------------------------------

/// 12- or 24-hour display of a [`TimeEdit`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Clock {
    /// As the locale writes times.
    #[default]
    Locale,
    H24,
    H12,
}

impl Clock {
    fn hour12(self) -> bool {
        match self {
            Clock::Locale => !locale::uses_24h(),
            Clock::H24 => false,
            Clock::H12 => true,
        }
    }
}

/// A field of the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Segment {
    Hour,
    Minute,
    Second,
    /// AM/PM (12-hour display only).
    Period,
}

/// The rules of a time field without any UI: stepping, typing digits,
/// and the text with the byte range of every segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeModel {
    pub h: u8,
    pub m: u8,
    pub s: u8,
    pub seconds: bool,
    pub hour12: bool,
}

impl TimeModel {
    /// The text and where each segment is in it.
    pub fn layout(&self) -> (String, Vec<(Segment, Range<usize>)>) {
        let text = locale::locale().format_time_in(
            self.h,
            self.m,
            self.seconds.then_some(self.s),
            self.hour12,
        );
        let mut segs = Vec::new();
        let order = [Segment::Hour, Segment::Minute, Segment::Second];
        let mut start = None;
        for (i, c) in text
            .char_indices()
            .chain(std::iter::once((text.len(), ' ')))
        {
            match (c.is_ascii_digit(), start) {
                (true, None) => start = Some(i),
                (false, Some(s)) => {
                    if let Some(seg) = order.get(segs.len()) {
                        segs.push((*seg, s..i));
                    }
                    start = None;
                }
                _ => {}
            }
        }
        if self.hour12 {
            let end = segs.last().map_or(0, |(_, r)| r.end);
            let rest = text[end..].trim_start();
            if !rest.is_empty() {
                let from = text.len() - rest.len();
                segs.push((Segment::Period, from..text.len()));
            }
        }
        (text, segs)
    }

    /// Step a segment by `delta` (wrapping; the hour wraps within the
    /// day, the period toggles). True if the value changed.
    pub fn step(&mut self, seg: Segment, delta: i32) -> bool {
        let wrap = |v: u8, n: i32, modulus: i32| (i32::from(v) + n).rem_euclid(modulus) as u8;
        let old = (self.h, self.m, self.s);
        match seg {
            Segment::Hour => self.h = wrap(self.h, delta, 24),
            Segment::Minute => self.m = wrap(self.m, delta, 60),
            Segment::Second => self.s = wrap(self.s, delta, 60),
            Segment::Period => {
                if delta != 0 {
                    self.h = (self.h + 12) % 24;
                }
            }
        }
        old != (self.h, self.m, self.s)
    }

    pub fn set_period(&mut self, pm: bool) -> bool {
        if (self.h >= 12) == pm {
            return false;
        }
        self.h = (self.h + 12) % 24;
        true
    }

    /// Type a digit into a segment. `pending` holds the first digit of a
    /// two-digit entry. Returns (changed, move on to the next segment): a
    /// second digit, or a first digit that cannot start a valid two-digit
    /// number (a 3 for the hour of a 24-hour clock), completes the entry.
    pub fn type_digit(&mut self, seg: Segment, pending: &mut Option<u8>, d: u8) -> (bool, bool) {
        if d > 9 || seg == Segment::Period {
            return (false, false);
        }
        let (lo, hi) = match seg {
            Segment::Hour if self.hour12 => (1, 12),
            Segment::Hour => (0, 23),
            _ => (0, 59),
        };
        let value = match pending.take() {
            Some(first) => (first * 10 + d).clamp(lo, hi),
            None => {
                if d * 10 > hi {
                    d.clamp(lo, hi)
                } else {
                    *pending = Some(d);
                    d.max(lo)
                }
            }
        };
        let done = pending.is_none();
        let old = (self.h, self.m, self.s);
        match seg {
            Segment::Hour if self.hour12 => {
                self.h = value % 12 + if self.h >= 12 { 12 } else { 0 };
            }
            Segment::Hour => self.h = value,
            Segment::Minute => self.m = value,
            Segment::Second => self.s = value,
            Segment::Period => {}
        }
        (old != (self.h, self.m, self.s), done)
    }

    /// The segments in order for this display.
    pub fn segments(&self) -> Vec<Segment> {
        let mut v = vec![Segment::Hour, Segment::Minute];
        if self.seconds {
            v.push(Segment::Second);
        }
        if self.hour12 {
            v.push(Segment::Period);
        }
        v
    }
}

/// A time field with segments (hour, minute, optional seconds, AM/PM on a
/// 12-hour clock): Up/Down (or the wheel) change the segment, digits type
/// it (a full entry moves to the next segment), `:` or Right/Left move
/// between segments, `a`/`p` set AM/PM. Emits [`Event::Changed`].
pub struct TimeEdit {
    model: TimeModel,
    clock: Clock,
    segment: Segment,
    pending: Option<u8>,
    layout: Option<(String, f32, TextLayout)>,
    /// Text origin of the last paint (logical).
    origin: f32,
}

impl TimeEdit {
    pub fn new(h: u8, m: u8) -> TimeEdit {
        TimeEdit {
            model: TimeModel {
                h: h.min(23),
                m: m.min(59),
                s: 0,
                seconds: false,
                hour12: Clock::Locale.hour12(),
            },
            clock: Clock::Locale,
            segment: Segment::Hour,
            pending: None,
            layout: None,
            origin: 0.0,
        }
    }

    pub fn seconds(mut self, on: bool) -> TimeEdit {
        self.model.seconds = on;
        self
    }

    pub fn clock(mut self, c: Clock) -> TimeEdit {
        self.clock = c;
        self.model.hour12 = c.hour12();
        self.layout = None;
        self
    }

    /// (hour 0..=23, minute, second).
    pub fn value(&self) -> (u8, u8, u8) {
        (self.model.h, self.model.m, self.model.s)
    }

    /// True if it changed.
    pub fn set_value(&mut self, h: u8, m: u8, s: u8) -> bool {
        let new = (h.min(23), m.min(59), s.min(59));
        let changed = new != self.value();
        (self.model.h, self.model.m, self.model.s) = new;
        self.layout = None;
        changed
    }

    pub fn model(&self) -> &TimeModel {
        &self.model
    }

    fn move_segment(&mut self, delta: i32) -> bool {
        let segs = self.model.segments();
        let i = segs.iter().position(|s| *s == self.segment).unwrap_or(0) as i32;
        let n = i + delta;
        self.pending = None;
        match usize::try_from(n).ok().and_then(|n| segs.get(n)) {
            Some(s) => {
                self.segment = *s;
                true
            }
            None => false,
        }
    }

    fn changed(&mut self, cx: &mut Cx<'_>, did: bool) {
        if did {
            self.layout = None;
            cx.emit(Event::Changed(cx.id));
        }
        cx.repaint();
    }

    fn ensure_layout(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        s: f32,
    ) {
        let (text, _) = self.model.layout();
        let stale = !matches!(&self.layout, Some((t, sc, _)) if *t == text && *sc == s);
        if stale {
            let l = TextLayout::clone(&ts.layout_cached(&text, theme.text_style(look), None, s));
            self.layout = Some((text, s, l));
        }
    }
}

impl Widget for TimeEdit {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.input);
        let st = cx.theme.text_style(&look);
        let widest = TimeModel {
            h: 10,
            m: 38,
            s: 38,
            ..self.model.clone()
        };
        let (text, _) = widest.layout();
        let w = cx
            .text
            .layout_cached(&text, st, None, cx.scale)
            .width()
            .ceil();
        let h = cx.theme.metrics.control_h;
        Measured::from((w + 2.0 * look.pad_x + h * 0.3, h))
            .with_baseline(super::control_baseline(cx, &look, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.input);
        let s = cx.scale;
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let inner = control_frame(cx, &look, cx.px, false);
        self.ensure_layout(cx.text, cx.theme, &look, s);
        let Some((_, _, l)) = &self.layout else {
            return;
        };
        let (tx, ty) = baseline_origin(cx.bounds, inner, px(look.pad_x, s), l, s);
        self.origin = tx / s;
        let clip = cx.painter.clip();
        cx.painter.set_clip(clip.intersect(&inner));
        cx.painter.text(cx.text, l, tx, ty, look.fg);
        if cx.focused && cx.window_focused {
            let (_, segs) = self.model.layout();
            if let Some((_, r)) = segs.iter().find(|(sg, _)| *sg == self.segment) {
                for rc in l.selection_rects(r.clone()) {
                    let rp = PxRect::new(
                        (tx + rc.x * s).round() as i32,
                        (ty + rc.y * s).round() as i32,
                        (tx + (rc.x + rc.w) * s).round() as i32,
                        (ty + (rc.y + rc.h) * s).round() as i32,
                    );
                    cx.painter.fill(rp, look.selection);
                    cx.painter.set_clip(clip.intersect(&inner).intersect(&rp));
                    cx.painter.text(cx.text, l, tx, ty, look.selection_text);
                    cx.painter.set_clip(clip.intersect(&inner));
                }
            }
        }
        cx.painter.set_clip(clip);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        match ev {
            Input::Press {
                button: BUTTON_LEFT,
                x,
                ..
            } => {
                cx.request_focus();
                let look = cx.look(&cx.theme.input);
                self.ensure_layout(cx.text, cx.theme, &look, cx.scale);
                if let Some((_, _, l)) = &self.layout {
                    let i = l.hit(*x - self.origin, 0.0);
                    let (_, segs) = self.model.layout();
                    // The segment under the click, else the nearest.
                    let nearest = segs.iter().min_by_key(|(_, r)| {
                        if i < r.start {
                            r.start - i
                        } else {
                            i.saturating_sub(r.end)
                        }
                    });
                    if let Some((sg, _)) = nearest {
                        self.segment = *sg;
                        self.pending = None;
                    }
                }
                cx.repaint();
                true
            }
            Input::Release {
                button: BUTTON_LEFT,
                ..
            } => true,
            Input::Scroll { dy, steps120_y, .. } => {
                let n = if *steps120_y != 0 {
                    -steps120_y / 120
                } else if *dy != 0.0 {
                    -(dy.signum() as i32)
                } else {
                    return false;
                };
                let did = self.model.step(self.segment, n);
                self.changed(cx, did);
                true
            }
            Input::Key(k) if !k.mods.ctrl && !k.mods.alt && !k.mods.logo => {
                match k.key {
                    Key::Up | Key::Down => {
                        let n = if k.key == Key::Up { 1 } else { -1 };
                        self.pending = None;
                        let did = self.model.step(self.segment, n);
                        self.changed(cx, did);
                    }
                    Key::PageUp | Key::PageDown => {
                        let n = if k.key == Key::PageUp { 10 } else { -10 };
                        self.pending = None;
                        let did = self.model.step(self.segment, n);
                        self.changed(cx, did);
                    }
                    Key::Left => {
                        if !self.move_segment(-1) {
                            return false;
                        }
                        cx.repaint();
                    }
                    Key::Right => {
                        if !self.move_segment(1) {
                            return false;
                        }
                        cx.repaint();
                    }
                    Key::Home => {
                        self.segment = Segment::Hour;
                        self.pending = None;
                        cx.repaint();
                    }
                    Key::End => {
                        if let Some(last) = self.model.segments().last() {
                            self.segment = *last;
                        }
                        self.pending = None;
                        cx.repaint();
                    }
                    Key::Enter => cx.emit(Event::Submitted(cx.id)),
                    _ => {
                        let Some(t) = &k.text else { return false };
                        let mut used = false;
                        for c in t.chars() {
                            used = true;
                            match c {
                                '0'..='9' => {
                                    let d = c as u8 - b'0';
                                    let (did, next) =
                                        self.model.type_digit(self.segment, &mut self.pending, d);
                                    if next {
                                        self.move_segment(1);
                                    }
                                    self.changed(cx, did);
                                }
                                ':' | '.' | ' ' => {
                                    self.move_segment(1);
                                    cx.repaint();
                                }
                                'a' | 'A' | 'p' | 'P' if self.model.hour12 => {
                                    let did = self.model.set_period(matches!(c, 'p' | 'P'));
                                    self.changed(cx, did);
                                }
                                c if c.is_control() => used = false,
                                _ => {}
                            }
                        }
                        return used;
                    }
                }
                true
            }
            Input::FocusIn | Input::FocusOut => {
                self.pending = None;
                cx.repaint();
                false
            }
            _ => false,
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        CursorShape::Text
    }

    fn invalidate(&mut self) {
        self.layout = None;
    }

    fn access(&self) -> Access {
        Access {
            role: Role::SpinButton,
            label: Some("Time".into()),
            value: Some(self.model.layout().0),
            ..Access::default()
        }
    }

    fn form_value(&self) -> Option<crate::dialog::Value> {
        let (h, m, s) = self.value();
        Some(crate::dialog::Value::Text(format!("{h:02}:{m:02}:{s:02}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(h: u8, m: u8, hour12: bool) -> TimeModel {
        TimeModel {
            h,
            m,
            s: 7,
            seconds: false,
            hour12,
        }
    }

    #[test]
    fn segments_have_their_byte_ranges() {
        let (text, segs) = model(14, 3, false).layout();
        assert_eq!(text, "14:03");
        assert_eq!(segs.len(), 2);
        assert_eq!(&text[segs[0].1.clone()], "14");
        assert_eq!(&text[segs[1].1.clone()], "03");
        let mut m = model(14, 3, true);
        m.seconds = true;
        let (text, segs) = m.layout();
        assert_eq!(text, "2:03:07 PM");
        let names: Vec<&str> = segs.iter().map(|(_, r)| &text[r.clone()]).collect();
        assert_eq!(names, ["2", "03", "07", "PM"]);
        assert_eq!(segs[3].0, Segment::Period);
        assert_eq!(m.segments().len(), 4);
        assert_eq!(model(1, 1, false).segments().len(), 2);
    }

    #[test]
    fn stepping_wraps_each_segment_alone() {
        let mut m = model(23, 59, false);
        assert!(m.step(Segment::Hour, 1));
        assert_eq!(
            (m.h, m.m),
            (0, 59),
            "the hour wraps without touching the minute"
        );
        assert!(m.step(Segment::Minute, 1));
        assert_eq!((m.h, m.m), (0, 0));
        assert!(m.step(Segment::Minute, -1));
        assert_eq!(m.m, 59);
        assert!(m.step(Segment::Hour, -1));
        assert_eq!(m.h, 23);
        assert!(!m.step(Segment::Hour, 24), "a full day is no change");
        let mut m = model(9, 0, true);
        assert!(m.step(Segment::Period, 1));
        assert_eq!(m.h, 21);
        assert!(m.step(Segment::Period, -1));
        assert_eq!(m.h, 9);
        assert!(!m.step(Segment::Period, 0));
        assert!(!m.set_period(false));
        assert!(m.set_period(true));
        assert_eq!(m.h, 21);
    }

    #[test]
    fn typing_digits_fills_and_advances() {
        let mut m = model(0, 0, false);
        let mut p = None;
        // "07": 0 could start 00..09, so it waits for a second digit.
        assert_eq!(m.type_digit(Segment::Hour, &mut p, 0), (false, false));
        assert_eq!(m.type_digit(Segment::Hour, &mut p, 7), (true, true));
        assert_eq!(m.h, 7);
        // A 3 can only be 3 (30 is not an hour): complete at once.
        assert_eq!(m.type_digit(Segment::Hour, &mut p, 3), (true, true));
        assert_eq!(m.h, 3);
        // 2 then 5: 25 is clamped to 23.
        m.type_digit(Segment::Hour, &mut p, 2);
        assert_eq!(m.h, 2, "the first digit already shows");
        assert_eq!(m.type_digit(Segment::Hour, &mut p, 5), (true, true));
        assert_eq!(m.h, 23);
        // Minutes: 6 cannot start a minute.
        assert_eq!(m.type_digit(Segment::Minute, &mut p, 6), (true, true));
        assert_eq!(m.m, 6);
        m.type_digit(Segment::Minute, &mut p, 5);
        m.type_digit(Segment::Minute, &mut p, 9);
        assert_eq!(m.m, 59);
        assert_eq!(m.type_digit(Segment::Period, &mut p, 1), (false, false));
        assert_eq!(m.type_digit(Segment::Minute, &mut p, 10), (false, false));
    }

    #[test]
    fn typing_on_a_twelve_hour_clock_keeps_am_and_pm() {
        let mut m = model(15, 0, true); // 3 PM
        let mut p = None;
        m.type_digit(Segment::Hour, &mut p, 1);
        m.type_digit(Segment::Hour, &mut p, 1);
        assert_eq!(m.h, 23, "11 PM");
        m.type_digit(Segment::Hour, &mut p, 1);
        m.type_digit(Segment::Hour, &mut p, 2);
        assert_eq!(m.h, 12, "12 PM is noon");
        m.set_period(false);
        assert_eq!(m.h, 0, "12 AM is midnight");
        // 0 is not a 12-hour hour: it shows as 1 until completed.
        m.type_digit(Segment::Hour, &mut p, 0);
        m.type_digit(Segment::Hour, &mut p, 0);
        assert_eq!(m.h, 1);
        // 5 completes at once on a 12-hour clock (50 is not an hour).
        assert_eq!(m.type_digit(Segment::Hour, &mut p, 5), (true, true));
        assert_eq!(m.h, 5);
    }

    #[test]
    fn the_editor_keeps_values_in_range() {
        let mut t = TimeEdit::new(99, 99).clock(Clock::H24).seconds(true);
        assert_eq!(t.value(), (23, 59, 0));
        assert!(t.set_value(7, 5, 3));
        assert!(!t.set_value(7, 5, 3));
        assert_eq!(t.model().layout().0, "07:05:03");
        assert!(t.set_value(70, 70, 70));
        assert_eq!(t.value(), (23, 59, 59));
        let t12 = TimeEdit::new(13, 0).clock(Clock::H12);
        assert_eq!(t12.model().layout().0, "1:00 PM");
    }

    #[test]
    fn dates_chosen_in_the_popup_round_trip() {
        let mut e = DateEdit::new(CivilDate::new(2026, 12, 9).unwrap());
        assert_eq!(e.value().to_string(), "2026-12-09");
        assert!(e.set_value(CivilDate::new(2028, 2, 29).unwrap()));
        assert!(!e.set_value(CivilDate::new(2028, 2, 29).unwrap()));
        assert!(e.typed_is_current());
        // What the field shows is what the locale reads back.
        let text = e.input.value().to_string();
        assert_eq!(locale::locale().parse_date(&text), Some(e.value()));
    }
}
