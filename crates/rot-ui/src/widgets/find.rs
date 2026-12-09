//! Find and replace: the [`FindBar`] strip and the [`Matcher`] that does
//! the matching, shared by every text-showing app (Editor, Reader).
//!
//! The bar owns only the question: the query, the replacement and four
//! options. It does not search; the app asks a [`Matcher`] for the
//! matches in its text, reports their number with [`FindBar::set_count`]
//! and reacts to the events:
//!
//! * [`Event::Changed`]: the query or an option changed (search again).
//! * [`Event::Command`] `find_next` (Enter), `find_previous` (Shift+Enter),
//!   `replace` (Enter in the replacement), `replace_all` (Ctrl+Enter) and
//!   `find_close` (Esc).
//!
//! Keys while the bar has the focus: Tab and Shift+Tab move between the two
//! fields, Alt+C, Alt+W, Alt+R and Alt+S toggle case, whole word, regular
//! expression and selection-only. The app binds Ctrl+F (open),
//! F3 and Shift+F3 itself.

use crate::widget::{Constraint, MeasureCx, Measured};
use std::fmt::Write as _;
use std::ops::Range;

use regex::{Regex, RegexBuilder};

use crate::geom::{Bounds, PxRect, snap};
use crate::theme::Tone;
use crate::widget::{
    Access, BUTTON_LEFT, CursorShape, Cx, Event, ImeState, Input, Key, KeyPress, PaintCx, Role,
    Widget,
};

use super::toolbar::flat_button;
use super::{TextInput, text_origin, within};

/// What a search matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOpts {
    /// Match case (off: case-insensitive).
    pub case: bool,
    /// Whole words only.
    pub word: bool,
    /// The query is a regular expression (off: literal text).
    pub regex: bool,
    /// Search only the selection (the app restricts the text it searches;
    /// the matcher itself does not know about selections).
    pub in_selection: bool,
}

/// A compiled query. Matches are never empty (a pattern such as `x*` finds
/// only the `x` runs), and `^` / `$` match at line boundaries.
pub struct Matcher {
    re: Option<Regex>,
    regex: bool,
}

impl Matcher {
    /// Compile `query`; an empty query matches nothing. Errors are one-line
    /// messages for the user.
    pub fn new(query: &str, opts: FindOpts) -> Result<Matcher, String> {
        if query.is_empty() {
            return Ok(Matcher {
                re: None,
                regex: opts.regex,
            });
        }
        let pat = if opts.regex {
            query.to_string()
        } else {
            regex::escape(query)
        };
        let pat = if opts.word {
            format!(r"\b(?:{pat})\b")
        } else {
            pat
        };
        let re = RegexBuilder::new(&pat)
            .case_insensitive(!opts.case)
            .multi_line(true)
            .build()
            .map_err(|e| one_line(&e.to_string()))?;
        Ok(Matcher {
            re: Some(re),
            regex: opts.regex,
        })
    }

    /// No query: nothing matches.
    pub fn is_empty(&self) -> bool {
        self.re.is_none()
    }

    /// Byte ranges of the matches in `hay`, in order, not overlapping.
    pub fn find_iter<'a>(&'a self, hay: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        self.re
            .iter()
            .flat_map(move |re| re.find_iter(hay))
            .filter(|m| !m.is_empty())
            .map(|m| m.range())
    }

    /// The replacement for the match `m` of `hay`: `$1` and `${name}` expand
    /// to capture groups of a regular expression; literal queries insert
    /// `replacement` as typed.
    pub fn expand(&self, hay: &str, m: Range<usize>, replacement: &str) -> String {
        if !self.regex {
            return replacement.to_string();
        }
        let mut out = String::new();
        if let Some(caps) = self
            .re
            .as_ref()
            .and_then(|re| re.captures_at(hay, m.start))
            .filter(|c| c.get(0).is_some_and(|g| g.range() == m))
        {
            caps.expand(replacement, &mut out);
        } else {
            out.push_str(replacement);
        }
        out
    }
}

/// The last line of a regex error (the one that says what is wrong).
fn one_line(e: &str) -> String {
    let line = e
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("invalid pattern");
    line.strip_prefix("error: ").unwrap_or(line).to_string()
}

// ── the bar ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Query,
    Replacement,
    Case,
    Word,
    Regex,
    Selection,
    Prev,
    Next,
    Close,
    Replace,
    ReplaceAll,
    Count,
}

impl Part {
    fn button(self) -> bool {
        !matches!(self, Part::Query | Part::Replacement | Part::Count)
    }
    fn tip(self) -> &'static str {
        match self {
            Part::Case => "Match case (Alt+C)",
            Part::Word => "Whole word (Alt+W)",
            Part::Regex => "Regular expression (Alt+R)",
            Part::Selection => "In selection (Alt+S)",
            Part::Prev => "Previous match (Shift+Enter)",
            Part::Next => "Next match (Enter)",
            Part::Close => "Close (Esc)",
            Part::Replace => "Replace this match (Enter)",
            Part::ReplaceAll => "Replace all matches (Ctrl+Enter)",
            _ => "",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Part::Case => "Aa",
            Part::Word => "W",
            Part::Regex => ".*",
            Part::Selection => "Sel",
            Part::Replace => "Replace",
            Part::ReplaceAll => "All",
            _ => "",
        }
    }
}

/// Widths of the parts that depend on text (logical px).
#[derive(Clone, Copy, Debug, Default)]
struct Widths {
    case: f32,
    word: f32,
    regex: f32,
    sel: f32,
    count: f32,
    replace: f32,
    all: f32,
}

/// Where each part sits in a bar `w` wide (rows `h` high, `gap` apart, `pad`
/// around). Pure.
fn find_rects(
    w: f32,
    h: f32,
    gap: f32,
    pad: f32,
    replace: bool,
    wd: &Widths,
) -> Vec<(Part, Bounds)> {
    let mut out = Vec::new();
    let (x0, mut x1) = (pad, (w - pad).max(pad));
    let (y0, y1) = (pad, pad + h);
    let mut put = |part: Part, width: f32, x1: &mut f32, y0: f32| {
        let end = (*x1).max(x0);
        let b = Bounds::new((end - width).max(x0), y0, end, y0 + h);
        *x1 = b.x0 - gap;
        out.push((part, b));
    };
    put(Part::Close, h, &mut x1, y0);
    put(Part::Next, h, &mut x1, y0);
    put(Part::Prev, h, &mut x1, y0);
    put(Part::Selection, wd.sel, &mut x1, y0);
    put(Part::Regex, wd.regex, &mut x1, y0);
    put(Part::Word, wd.word, &mut x1, y0);
    put(Part::Case, wd.case, &mut x1, y0);
    put(Part::Count, wd.count, &mut x1, y0);
    out.push((Part::Query, Bounds::new(x0, y0, x1.max(x0), y1)));
    if replace {
        let (ry0, mut rx1) = (y1 + gap, (w - pad).max(pad));
        let ry1 = ry0 + h;
        let mut put2 = |part: Part, width: f32, rx1: &mut f32| {
            let end = (*rx1).max(x0);
            let b = Bounds::new((end - width).max(x0), ry0, end, ry1);
            *rx1 = b.x0 - gap;
            out.push((part, b));
        };
        put2(Part::ReplaceAll, wd.all, &mut rx1);
        put2(Part::Replace, wd.replace, &mut rx1);
        out.push((Part::Replacement, Bounds::new(x0, ry0, rx1.max(x0), ry1)));
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Query,
    Replacement,
}

/// See the module notes.
pub struct FindBar {
    query: TextInput,
    replacement: TextInput,
    replace: bool,
    opts: FindOpts,
    count: Option<(usize, usize)>,
    error: Option<String>,
    active: Field,
    /// The field that got the press and gets the drag.
    grab: Option<Field>,
    hover: Option<Part>,
    pressed: Option<Part>,
    /// The match count as shown, rewritten in place on every paint.
    count_buf: String,
    rects: Vec<(Part, Bounds)>,
    /// Box and scale `rects` were computed for.
    arranged: Option<(Bounds, f32, bool)>,
    widths: Widths,
    /// Masks of the previous, next and close buttons.
    glyphs: [super::Glyph; 3],
}

impl Default for FindBar {
    fn default() -> FindBar {
        FindBar::new()
    }
}

impl FindBar {
    pub fn new() -> FindBar {
        FindBar {
            query: TextInput::new().placeholder("Find"),
            replacement: TextInput::new().placeholder("Replace with"),
            replace: false,
            opts: FindOpts::default(),
            count: None,
            error: None,
            active: Field::Query,
            grab: None,
            hover: None,
            pressed: None,
            count_buf: String::new(),
            rects: Vec::new(),
            arranged: None,
            widths: Widths::default(),
            glyphs: Default::default(),
        }
    }

    /// Show the replacement row.
    pub fn replace(mut self, on: bool) -> FindBar {
        self.replace = on;
        self
    }

    pub fn options(mut self, o: FindOpts) -> FindBar {
        self.opts = o;
        self
    }

    pub fn query(&self) -> &str {
        self.query.value()
    }

    pub fn replacement(&self) -> &str {
        self.replacement.value()
    }

    pub fn opts(&self) -> FindOpts {
        self.opts
    }

    pub fn replace_shown(&self) -> bool {
        self.replace
    }

    /// Show or hide the replacement row (Ctrl+H); true if it changed.
    pub fn set_replace(&mut self, on: bool) -> bool {
        if self.replace == on {
            return false;
        }
        self.replace = on;
        if !on {
            self.active = Field::Query;
        }
        self.arranged = None;
        true
    }

    /// Replace the query (the selected word when the bar opens); true if it
    /// changed. The text is selected, ready to be typed over.
    pub fn set_query(&mut self, q: impl Into<String>) -> bool {
        let changed = self.query.set_value(q);
        self.focus_query();
        changed
    }

    /// Make the query the field that takes keys, with its text selected.
    pub fn focus_query(&mut self) {
        self.active = Field::Query;
        let n = self.query.value().len();
        self.query.select(0..n);
    }

    /// Make the replacement the field that takes keys (when shown).
    pub fn focus_replacement(&mut self) {
        if self.replace {
            self.active = Field::Replacement;
            let n = self.replacement.value().len();
            self.replacement.select(0..n);
        }
    }

    /// The number of matches: `Some((current, total))` reads "3 of 17";
    /// `Some((0, 0))` reads "No matches" in the urgent tone; `None` shows
    /// nothing (empty query). True if it changed.
    pub fn set_count(&mut self, c: Option<(usize, usize)>) -> bool {
        if self.count == c {
            return false;
        }
        self.count = c;
        true
    }

    /// An invalid query ([`Matcher::new`] failed): shown instead of the
    /// count, the message as its tooltip. `None` clears it.
    pub fn set_error(&mut self, e: Option<String>) -> bool {
        if self.error == e {
            return false;
        }
        self.error = e;
        true
    }

    fn field(&mut self, f: Field) -> &mut TextInput {
        match f {
            Field::Query => &mut self.query,
            Field::Replacement => &mut self.replacement,
        }
    }

    /// The count text (empty when there is none) written over `buf`.
    fn write_count(&self, buf: &mut String) {
        buf.clear();
        // Writing to a `String` cannot fail.
        let _ = match self.count {
            _ if self.error.is_some() => write!(buf, "Invalid pattern"),
            Some((0, 0)) => write!(buf, "No matches"),
            Some((i, n)) => write!(buf, "{i} of {n}"),
            None => Ok(()),
        };
    }

    fn count_str(&self) -> String {
        let mut s = String::new();
        self.write_count(&mut s);
        s
    }

    fn arrange(
        &mut self,
        ts: &mut rot_text::TextSystem,
        theme: &crate::Theme,
        look: &crate::Look,
        scale: f32,
        b: Bounds,
    ) {
        let key = (b, scale, self.replace);
        let m = theme.metrics;
        let pad_x = look.pad_x;
        let face = theme.text_style(look);
        let mut text_w = |s: &str| ts.layout_cached(s, face, None, scale).width();
        // The widest the count can read, so the query does not jump.
        let count_w = text_w("No matches").max(text_w("9999 of 9999"));
        let mut button_w = |p: Part| (text_w(p.label()) + 2.0 * pad_x).max(m.control_h);
        let widths = Widths {
            case: button_w(Part::Case),
            word: button_w(Part::Word),
            regex: button_w(Part::Regex),
            sel: button_w(Part::Selection),
            replace: button_w(Part::Replace),
            all: button_w(Part::ReplaceAll),
            count: count_w + m.sm,
        };
        if self.arranged == Some(key) && self.widths.count == widths.count {
            return;
        }
        self.widths = widths;
        self.rects = find_rects(b.w(), m.control_h, m.xs, m.xs, self.replace, &widths)
            .into_iter()
            .map(|(p, r)| (p, r.translate(b.x0, b.y0)))
            .collect();
        self.arranged = Some(key);
    }

    fn rect_of(&self, p: Part) -> Option<Bounds> {
        self.rects.iter().find(|(q, _)| *q == p).map(|(_, b)| *b)
    }

    fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        self.rects
            .iter()
            .rev()
            .find(|(_, b)| b.contains(x, y))
            .map(|(p, _)| *p)
    }

    fn toggled(&self, p: Part) -> bool {
        match p {
            Part::Case => self.opts.case,
            Part::Word => self.opts.word,
            Part::Regex => self.opts.regex,
            Part::Selection => self.opts.in_selection,
            _ => false,
        }
    }

    /// Run a button's action.
    fn activate(&mut self, cx: &mut Cx<'_>, p: Part) {
        let cmd = match p {
            Part::Case => return self.toggle(cx, p),
            Part::Word => return self.toggle(cx, p),
            Part::Regex => return self.toggle(cx, p),
            Part::Selection => return self.toggle(cx, p),
            Part::Prev => "find_previous",
            Part::Next => "find_next",
            Part::Close => "find_close",
            Part::Replace => "replace",
            Part::ReplaceAll => "replace_all",
            _ => return,
        };
        cx.emit(Event::Command(cmd.to_string()));
    }

    fn toggle(&mut self, cx: &mut Cx<'_>, p: Part) {
        match p {
            Part::Case => self.opts.case = !self.opts.case,
            Part::Word => self.opts.word = !self.opts.word,
            Part::Regex => self.opts.regex = !self.opts.regex,
            Part::Selection => self.opts.in_selection = !self.opts.in_selection,
            _ => return,
        }
        cx.emit(Event::Changed(cx.id));
        cx.repaint();
    }

    /// Run `f` on the field with the context narrowed to its box.
    fn with_field<R>(
        &mut self,
        cx: &mut Cx<'_>,
        f: Field,
        run: impl FnOnce(&mut TextInput, &mut Cx<'_>) -> R,
    ) -> R {
        let part = if f == Field::Query {
            Part::Query
        } else {
            Part::Replacement
        };
        let outer = (cx.bounds, cx.focused);
        if let Some(b) = self.rect_of(part) {
            cx.bounds = b;
        }
        cx.focused = outer.1 && self.active == f;
        let before = cx.events.len();
        let r = run(self.field(f), cx);
        if f == Field::Replacement {
            // Typing a replacement does not change the search.
            let kept: Vec<Event> = cx
                .events
                .drain(before..)
                .filter(|e| !matches!(e, Event::Changed(_) | Event::Submitted(_)))
                .collect();
            cx.events.extend(kept);
        }
        cx.bounds = outer.0;
        cx.focused = outer.1;
        r
    }

    fn key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        let m = k.mods;
        match k.key {
            Key::Escape if m == Default::default() => {
                cx.emit(Event::Command("find_close".into()));
                true
            }
            Key::Enter => {
                let cmd = if m.ctrl {
                    "replace_all"
                } else if self.active == Field::Replacement {
                    "replace"
                } else if m.shift {
                    "find_previous"
                } else {
                    "find_next"
                };
                cx.emit(Event::Command(cmd.into()));
                true
            }
            Key::Tab if !m.ctrl && !m.alt => {
                let to = match (self.active, m.shift, self.replace) {
                    (Field::Query, false, true) => Some(Field::Replacement),
                    (Field::Replacement, true, _) => Some(Field::Query),
                    _ => None,
                };
                match to {
                    Some(f) => {
                        self.active = f;
                        let n = self.field(f).value().len();
                        self.field(f).select(0..n);
                        cx.repaint();
                        true
                    }
                    None => false,
                }
            }
            Key::Char(c) if m.alt && !m.ctrl => {
                let p = match c.to_ascii_lowercase() {
                    'c' => Part::Case,
                    'w' => Part::Word,
                    'r' => Part::Regex,
                    's' => Part::Selection,
                    _ => return false,
                };
                self.toggle(cx, p);
                true
            }
            _ => {
                let f = self.active;
                self.with_field(cx, f, |t, cx| t.input(cx, &Input::Key(k.clone())))
            }
        }
    }
}

/// The arrow or cross of a find-bar button, in a square of ~32 % of the
/// button's height centred in `r`; `cache` holds its mask.
fn glyph(
    cx: &mut PaintCx<'_, '_>,
    cache: &mut super::Glyph,
    r: PxRect,
    p: Part,
    c: rot_theme::Rgba,
) {
    let lw = cx.line(cx.theme.metrics.border) as f32;
    let side = (crate::geom::px(r.h() as f32 * 0.32, 1.0)).max(4);
    let (x0, y0) = (r.x0 + (r.w() - side) / 2, r.y0 + (r.h() - side) / 2);
    let area = PxRect::new(x0, y0, x0 + side, y0 + side);
    cache.draw(cx.painter, area, c, Some(lw), |s, _| {
        let (a, z) = (lw / 2.0, s - lw / 2.0);
        let mut pb = tiny_skia::PathBuilder::new();
        match p {
            Part::Prev => {
                pb.move_to(a, s * 0.7);
                pb.line_to(s / 2.0, s * 0.3);
                pb.line_to(z, s * 0.7);
            }
            Part::Next => {
                pb.move_to(a, s * 0.3);
                pb.line_to(s / 2.0, s * 0.7);
                pb.line_to(z, s * 0.3);
            }
            _ => return super::search::cross(s, lw),
        }
        pb.finish()
    });
}

impl Widget for FindBar {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        let m = cx.theme.metrics;
        let rows = if self.replace { 2.0 } else { 1.0 };
        Measured::from((
            m.control_h * 14.0,
            rows * m.control_h + (rows - 1.0) * m.xs + 2.0 * m.xs,
        ))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        let look = cx.look(&cx.theme.toolbar);
        let s = cx.scale;
        self.arrange(cx.text, cx.theme, &look, s, cx.bounds);
        if let Some(bg) = look.bg {
            cx.painter.fill(cx.px, bg);
        }
        let lw = cx.line(1.0);
        let rects = std::mem::take(&mut self.rects);
        let (outer_b, outer_px, outer_focus) = (cx.bounds, cx.px, cx.focused);
        for (p, b) in &rects {
            let r = snap(*b, s);
            match p {
                Part::Query | Part::Replacement => {
                    let f = if *p == Part::Query {
                        Field::Query
                    } else {
                        Field::Replacement
                    };
                    cx.bounds = *b;
                    cx.px = r;
                    cx.focused = outer_focus && self.active == f;
                    self.field(f).paint(cx);
                    cx.bounds = outer_b;
                    cx.px = outer_px;
                    cx.focused = outer_focus;
                }
                Part::Count => {
                    let mut text = std::mem::take(&mut self.count_buf);
                    self.write_count(&mut text);
                    if text.is_empty() {
                        self.count_buf = text;
                        continue;
                    }
                    let urgent = self.error.is_some() || self.count == Some((0, 0));
                    let c = if urgent {
                        cx.tone(&look, Tone::Urgent)
                    } else {
                        look.muted
                    };
                    let l = cx
                        .text
                        .layout_cached(&text, cx.theme.text_style(&look), None, s);
                    self.count_buf = text;
                    let tw = crate::geom::px(l.width(), s);
                    let (x, y) = text_origin(within(r, s), r, (r.w() - tw).max(0), &l, s);
                    cx.painter.text(cx.text, &l, x, y, c);
                }
                btn => {
                    let on = self.toggled(*btn);
                    let hover = !cx.disabled && self.hover == Some(*btn);
                    let down = on || (hover && self.pressed == Some(*btn));
                    flat_button(cx, &look, r, hover, down);
                    match btn {
                        Part::Prev | Part::Next | Part::Close => {
                            let slot = match btn {
                                Part::Prev => 0,
                                Part::Next => 1,
                                _ => 2,
                            };
                            if let Some(g) = self.glyphs.get_mut(slot) {
                                glyph(cx, g, r, *btn, look.fg);
                            }
                        }
                        _ => {
                            let l = cx.text.layout_cached(
                                btn.label(),
                                cx.theme.text_style(&look),
                                None,
                                s,
                            );
                            let tw = crate::geom::px(l.width(), s);
                            let (x, mut y) =
                                text_origin(within(r, s), r, ((r.w() - tw) / 2).max(0), &l, s);
                            if down {
                                y += lw as f32;
                            }
                            cx.painter.text(cx.text, &l, x, y, look.fg);
                        }
                    }
                }
            }
        }
        self.rects = rects;
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let look = cx.look(&cx.theme.toolbar);
        self.arrange(cx.text, cx.theme, &look, cx.scale, cx.bounds);
        match ev {
            Input::PointerMove { x, y } => {
                if let Some(f) = self.grab {
                    return self.with_field(cx, f, |t, cx| t.input(cx, ev));
                }
                let h = self.part_at(*x, *y);
                if h != self.hover {
                    self.hover = h;
                    cx.repaint();
                }
                match h {
                    Some(Part::Query) => self.with_field(cx, Field::Query, |t, cx| t.input(cx, ev)),
                    Some(Part::Replacement) => {
                        self.with_field(cx, Field::Replacement, |t, cx| t.input(cx, ev))
                    }
                    _ => true,
                }
            }
            Input::PointerLeave => {
                self.hover = None;
                cx.repaint();
                false
            }
            Input::Press {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                let h = self.part_at(*x, *y);
                self.hover = h;
                match h {
                    Some(p @ (Part::Query | Part::Replacement)) => {
                        let f = if p == Part::Query {
                            Field::Query
                        } else {
                            Field::Replacement
                        };
                        self.active = f;
                        self.grab = Some(f);
                        cx.request_focus();
                        cx.repaint();
                        self.with_field(cx, f, |t, cx| t.input(cx, ev))
                    }
                    Some(p) if p.button() => {
                        self.pressed = Some(p);
                        cx.request_focus();
                        cx.repaint();
                        true
                    }
                    _ => true,
                }
            }
            Input::Release {
                button: BUTTON_LEFT,
                x,
                y,
                ..
            } => {
                if let Some(f) = self.grab.take() {
                    return self.with_field(cx, f, |t, cx| t.input(cx, ev));
                }
                let was = self.pressed.take();
                if let Some(p) = was
                    && self.part_at(*x, *y) == Some(p)
                {
                    self.activate(cx, p);
                }
                cx.repaint();
                true
            }
            Input::Key(k) => self.key(cx, k),
            Input::FocusIn => {
                cx.repaint();
                let f = self.active;
                self.with_field(cx, f, |t, cx| t.input(cx, ev))
            }
            Input::FocusOut => {
                self.pressed = None;
                self.grab = None;
                cx.repaint();
                for f in [Field::Query, Field::Replacement] {
                    self.with_field(cx, f, |t, cx| t.input(cx, ev));
                }
                false
            }
            Input::Press { .. } | Input::Release { .. } => {
                let f = self.active;
                self.with_field(cx, f, |t, cx| t.input(cx, ev))
            }
            _ => {
                let f = self.active;
                self.with_field(cx, f, |t, cx| t.input(cx, ev))
            }
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        match self.hover {
            Some(Part::Query | Part::Replacement) => CursorShape::Text,
            _ => CursorShape::Default,
        }
    }

    fn invalidate(&mut self) {
        self.query.invalidate();
        self.replacement.invalidate();
        self.arranged = None;
    }

    fn ime(&self) -> Option<ImeState> {
        match self.active {
            Field::Query => self.query.ime(),
            Field::Replacement => self.replacement.ime(),
        }
    }

    fn tooltip(&self) -> Option<(String, Bounds)> {
        let p = self.hover?;
        if p == Part::Count {
            return self
                .error
                .clone()
                .map(|e| (e, self.rect_of(p).unwrap_or_default()));
        }
        let tip = p.tip();
        (!tip.is_empty()).then(|| (tip.to_string(), self.rect_of(p).unwrap_or_default()))
    }

    fn access(&self) -> Access {
        let count = self.count_str();
        let label = if count.is_empty() {
            "Find".to_string()
        } else {
            format!("Find, {count}")
        };
        let items = self
            .rects
            .iter()
            .filter(|(p, _)| p.button())
            .map(|(p, b)| {
                let name = match p {
                    Part::Case => "Match case",
                    Part::Word => "Whole word",
                    Part::Regex => "Regular expression",
                    Part::Selection => "In selection",
                    Part::Prev => "Previous match",
                    Part::Next => "Next match",
                    Part::Close => "Close",
                    Part::Replace => "Replace",
                    _ => "Replace all",
                };
                (name.to_string(), self.toggled(*p), *b)
            })
            .collect();
        Access {
            role: Role::SearchInput,
            label: Some(label),
            value: Some(self.query.value().to_string()),
            items,
            ..Access::default()
        }
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn opts(case: bool, word: bool, regex: bool) -> FindOpts {
        FindOpts {
            case,
            word,
            regex,
            in_selection: false,
        }
    }

    fn all(q: &str, o: FindOpts, hay: &str) -> Vec<Range<usize>> {
        Matcher::new(q, o)
            .expect("compiles")
            .find_iter(hay)
            .collect()
    }

    #[test]
    fn literal_queries_are_escaped_and_case_follows_the_option() {
        assert_eq!(all("a.c", opts(true, false, false), "a.c abc A.C"), [0..3]);
        assert_eq!(
            all("a.c", opts(false, false, false), "a.c abc A.C"),
            [0..3, 8..11]
        );
        assert_eq!(
            all("(x)", opts(true, false, false), "f(x) g(x)"),
            [1..4, 6..9]
        );
        assert!(all("", opts(true, false, false), "anything").is_empty());
    }

    #[test]
    fn whole_words_and_regexes() {
        assert_eq!(
            all("cat", opts(true, true, false), "cat concat cat."),
            [0..3, 11..14]
        );
        assert_eq!(
            all(r"\d+", opts(true, false, true), "a1 b22 c333"),
            [1..2, 4..6, 8..11]
        );
        // Word applies to a pattern as a whole, alternatives included.
        assert_eq!(all("a|b", opts(true, true, true), "a ab b"), [0..1, 5..6]);
        // Lines: ^ and $ match at line boundaries.
        assert_eq!(all("^x", opts(true, false, true), "x\nxx\ny"), [0..1, 2..3]);
    }

    #[test]
    fn empty_matches_are_skipped() {
        assert_eq!(all("x*", opts(true, false, true), "axxb"), [1..3]);
    }

    #[test]
    fn unicode_ranges_are_byte_offsets_on_char_boundaries() {
        let hay = "häh Äh";
        let r = all("äh", opts(false, false, false), hay);
        assert_eq!(r.len(), 2);
        for m in r {
            assert!(hay.is_char_boundary(m.start) && hay.is_char_boundary(m.end));
            assert_eq!(hay[m].to_lowercase(), "äh");
        }
    }

    #[test]
    fn bad_patterns_give_a_one_line_message() {
        let Err(e) = Matcher::new("(unclosed", opts(true, false, true)) else {
            panic!("invalid")
        };
        assert!(!e.contains('\n') && !e.is_empty(), "{e:?}");
        // The same text as a literal is fine.
        assert!(Matcher::new("(unclosed", opts(true, false, false)).is_ok());
    }

    #[test]
    fn expand_uses_captures_only_for_regexes() {
        let hay = "key=value";
        let o = opts(true, false, true);
        let m = Matcher::new(r"(\w+)=(\w+)", o).expect("compiles");
        let r = m.find_iter(hay).next().expect("match");
        assert_eq!(m.expand(hay, r.clone(), "$2=$1"), "value=key");
        assert_eq!(m.expand(hay, r, "${1}_x"), "key_x");
        let lit = Matcher::new("key", opts(true, false, false)).expect("compiles");
        let r = lit.find_iter(hay).next().expect("match");
        assert_eq!(lit.expand(hay, r, "$1 stays"), "$1 stays");
    }

    use crate::tests::{Frame, px_of, ui_with};
    use crate::widget::{Id, Mods};
    use crate::{Layout, Ui};

    fn bar(scale: f32, replace: bool) -> (Ui, Id<FindBar>) {
        let mut id = None;
        let mut ui = ui_with(700.0, 120.0, scale, |ui| {
            let r = ui.root();
            ui.set_layout(r, Layout::column().align(crate::Align::Stretch));
            id = Some(ui.add(r, FindBar::new().replace(replace), Layout::default()));
        });
        let id = id.expect("added");
        ui.set_focus(Some(id.id()));
        ui.layout();
        (ui, id)
    }

    fn drain(ui: &mut Ui) -> Vec<Event> {
        std::iter::from_fn(|| ui.next_event())
            .filter(|e| !matches!(e, Event::FocusLost(_)))
            .collect()
    }

    fn alt(c: char) -> KeyPress {
        KeyPress {
            key: Key::Char(c),
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
            text: None,
            repeat: false,
        }
    }

    #[test]
    fn typing_changes_the_query_and_enter_keys_are_commands() {
        let (mut ui, id) = bar(1.0, false);
        ui.key(KeyPress::text("a"));
        ui.key(KeyPress::text("b"));
        assert_eq!(ui.get(id).expect("bar").query(), "ab");
        let ev = drain(&mut ui);
        assert_eq!(ev, [Event::Changed(id.id()), Event::Changed(id.id())]);
        ui.key(KeyPress::new(Key::Enter));
        ui.key(KeyPress::new(Key::Enter).with_mods(Mods {
            shift: true,
            ..Mods::default()
        }));
        ui.key(KeyPress::new(Key::Enter).with_mods(Mods {
            ctrl: true,
            ..Mods::default()
        }));
        ui.key(KeyPress::new(Key::Escape));
        let cmds: Vec<String> = drain(&mut ui)
            .into_iter()
            .filter_map(|e| match e {
                Event::Command(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(
            cmds,
            ["find_next", "find_previous", "replace_all", "find_close"]
        );
    }

    #[test]
    fn options_toggle_with_alt_keys_and_report_changes() {
        let (mut ui, id) = bar(1.0, false);
        ui.key(alt('c'));
        ui.key(alt('r'));
        let o = ui.get(id).expect("bar").opts();
        assert!(o.case && o.regex && !o.word && !o.in_selection);
        assert_eq!(
            drain(&mut ui),
            [Event::Changed(id.id()), Event::Changed(id.id())]
        );
        ui.key(alt('c'));
        assert!(!ui.get(id).expect("bar").opts().case);
    }

    #[test]
    fn tab_moves_to_the_replacement_whose_typing_is_not_a_search_change() {
        let (mut ui, id) = bar(1.0, true);
        ui.key(KeyPress::text("x"));
        drain(&mut ui);
        ui.key(KeyPress::new(Key::Tab));
        ui.key(KeyPress::text("y"));
        ui.key(KeyPress::text("z"));
        assert_eq!(ui.get(id).expect("bar").query(), "x");
        assert_eq!(ui.get(id).expect("bar").replacement(), "yz");
        assert!(
            drain(&mut ui).is_empty(),
            "no search change for replacement text"
        );
        // Enter in the replacement replaces; Ctrl+Enter replaces all.
        ui.key(KeyPress::new(Key::Enter));
        assert_eq!(drain(&mut ui), [Event::Command("replace".into())]);
        // Shift+Tab goes back to the query.
        ui.key(KeyPress::new(Key::Tab).with_mods(Mods {
            shift: true,
            ..Mods::default()
        }));
        // The field's text is selected on arrival: typing replaces it.
        ui.key(KeyPress::text("q"));
        assert_eq!(ui.get(id).expect("bar").query(), "q");
        assert_eq!(ui.get(id).expect("bar").replacement(), "yz");
    }

    #[test]
    fn clicking_a_button_runs_its_command_and_toggles_paint_recessed() {
        for scale in [1.0, 1.5] {
            let (mut ui, id) = bar(scale, false);
            let mut f = Frame::new(&ui);
            f.paint(&mut ui);
            let find_rect = |ui: &Ui, p: Part| ui.get(id).expect("bar").rect_of(p).expect("part");
            let c = find_rect(&ui, Part::Next);
            ui.pointer_move((c.x0 + c.x1) / 2.0, (c.y0 + c.y1) / 2.0);
            ui.pointer_button(BUTTON_LEFT, true, 0);
            ui.pointer_button(BUTTON_LEFT, false, 5);
            assert!(
                drain(&mut ui).contains(&Event::Command("find_next".into())),
                "scale {scale}"
            );
            // The case toggle: click, the option is on and its box is recessed.
            let t = find_rect(&ui, Part::Case);
            let tp = snap(t, scale);
            let colors = ui.theme().tokens.colors.clone();
            f.paint(&mut ui);
            assert_ne!(f.px(tp.x0, tp.y0), colors.bevel_dark);
            ui.pointer_move((t.x0 + t.x1) / 2.0, (t.y0 + t.y1) / 2.0);
            ui.pointer_button(BUTTON_LEFT, true, 10);
            ui.pointer_button(BUTTON_LEFT, false, 15);
            assert!(ui.get(id).expect("bar").opts().case);
            ui.pointer_move(1.0, 100.0);
            f.paint(&mut ui);
            assert_eq!(
                f.px(tp.x0, tp.y0),
                colors.bevel_dark,
                "recessed at scale {scale}"
            );
        }
    }

    #[test]
    fn count_reads_as_text_and_no_matches_is_urgent() {
        let (mut ui, id) = bar(1.0, false);
        let mut f = Frame::new(&ui);
        f.paint(&mut ui);
        assert!(ui.get_mut(id).expect("bar").set_count(Some((3, 17))));
        assert!(!ui.get_mut(id).expect("bar").set_count(Some((3, 17))));
        let a = ui.get(id).expect("bar").access();
        assert_eq!(a.label.as_deref(), Some("Find, 3 of 17"));
        ui.get_mut(id).expect("bar").set_count(Some((0, 0)));
        assert_eq!(
            ui.get(id).expect("bar").access().label.as_deref(),
            Some("Find, No matches")
        );
        // The urgent tone shows up in the count's box.
        f.paint(&mut ui);
        let r = px_of(&ui, id);
        let c = snap(
            ui.get(id)
                .expect("bar")
                .rect_of(Part::Count)
                .expect("count"),
            1.0,
        );
        let urgent = ui.theme().tone(&ui.theme().toolbar, Tone::Urgent);
        let mut found = false;
        for y in c.y0..c.y1 {
            for x in c.x0..c.x1 {
                found |= f.px(x, y) == urgent;
            }
        }
        assert!(found, "urgent-coloured glyphs in {c:?} of {r:?}");
        // An invalid pattern replaces the count and explains itself.
        ui.get_mut(id)
            .expect("bar")
            .set_error(Some("unclosed group".into()));
        assert_eq!(
            ui.get(id).expect("bar").access().label.as_deref(),
            Some("Find, Invalid pattern")
        );
    }

    #[test]
    fn the_bar_reports_its_buttons_for_assistive_technology() {
        let (ui, id) = bar(1.0, true);
        let a = ui.get(id).expect("bar").access();
        assert_eq!(a.role, Role::SearchInput);
        let names: Vec<&str> = a.items.iter().map(|(n, _, _)| n.as_str()).collect();
        assert!(
            names.contains(&"Match case") && names.contains(&"Replace all"),
            "{names:?}"
        );
    }

    #[test]
    fn rects_put_the_buttons_at_the_right_and_the_fields_on_the_left() {
        let wd = Widths {
            case: 28.0,
            word: 28.0,
            regex: 28.0,
            sel: 36.0,
            count: 80.0,
            replace: 60.0,
            all: 40.0,
        };
        let r = find_rects(600.0, 24.0, 4.0, 4.0, true, &wd);
        let get = |p: Part| {
            r.iter()
                .find(|(q, _)| *q == p)
                .map(|(_, b)| *b)
                .expect("part")
        };
        assert_eq!(get(Part::Close).x1, 596.0);
        assert!(get(Part::Next).x1 < get(Part::Close).x0);
        assert!(get(Part::Prev).x1 < get(Part::Next).x0);
        assert!(get(Part::Count).x1 < get(Part::Case).x0);
        assert!(get(Part::Query).x1 < get(Part::Count).x0);
        assert_eq!(get(Part::Query).x0, 4.0);
        // Replacement row below, same left edge, buttons at the right.
        assert_eq!(get(Part::Replacement).x0, 4.0);
        assert!(get(Part::Replacement).y0 > get(Part::Query).y1);
        assert_eq!(get(Part::ReplaceAll).x1, 596.0);
        assert!(get(Part::Replacement).x1 < get(Part::Replace).x0);
        // No replacement row: nothing of it.
        let r = find_rects(600.0, 24.0, 4.0, 4.0, false, &wd);
        assert!(!r.iter().any(|(p, _)| *p == Part::Replacement));
        // Narrow bars keep the fields at least a sliver and never go negative.
        for w in [10.0, 120.0, 300.0] {
            for (_, b) in find_rects(w, 24.0, 4.0, 4.0, true, &wd) {
                assert!(b.x1 >= b.x0 && b.x0 >= 4.0, "{w}: {b:?}");
            }
        }
    }
}
