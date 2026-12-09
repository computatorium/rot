//! `TextArea`: the multi-line text and code editor widget.
//!
//! Layers, each testable without a window:
//!
//! - `buffer`: the rope and its offset ↔ line/column mapping;
//! - `doc`: what several views share (text, undo [`History`], highlighter,
//!   the log of recent edits that keeps the views in step);
//! - `lines`: one shaped line and tab expansion;
//! - `view`: metrics, geometry, the cache of shaped lines, scrolling;
//! - `ops`: editing commands (typing, auto-close, indent, newline);
//! - `input` / `paint`: behaviour and drawing of the widget.
//!
//! Only the lines on screen are shaped; their layouts live in a cache that
//! an edit adjusts (lines above stay, the edited line is rebuilt, lines
//! below move to their new index) instead of discarding, and a changed
//! highlight rebuilds only the visible lines whose spans really differ.

mod buffer;
mod doc;
mod input;
mod lines;
mod ops;
mod paint;
#[cfg(test)]
mod tests;
mod view;

use crate::widget::{Avail, Constraint, MeasureCx, Measured};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use rot_text::Rect;

use crate::edit::EditKind;
use crate::geom::PxRect;
use crate::scrollbar::Thumb;
use crate::theme::Tone;
use crate::widget::{Access, CursorShape, Cx, ImeState, Input, PaintCx, Role, Widget};

pub use doc::Highlighter;
use doc::{Doc, map_pos};
use lines::{Line, SynStyles};
use view::{Geom, Metrics};

/// A highlighted range ([`TextArea::set_marks`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A search match.
    Match,
    /// The match the search is on.
    CurrentMatch,
    /// A bracket matching the one at the caret.
    Bracket,
    /// A problem: underlined.
    Error,
}

/// How a [`TextArea`] looks and edits; every field has a builder on the
/// widget and a runtime setter through [`TextArea::set_options`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextAreaOptions {
    /// The monospace face (otherwise the UI face).
    pub mono: bool,
    /// Soft-wrap long lines at the view's width.
    pub wrap: bool,
    pub line_numbers: bool,
    /// Shade the caret's line.
    pub highlight_line: bool,
    pub read_only: bool,
    /// Columns per tab stop (1..=16).
    pub tab_width: u8,
    /// Tab inserts spaces (and indents with spaces) instead of a tab.
    pub insert_spaces: bool,
    /// Enter keeps the indentation of the line (and indents after an
    /// opening bracket).
    pub auto_indent: bool,
    /// Typing an opening bracket or quote adds the closing one.
    pub auto_close: bool,
    pub show_whitespace: bool,
    /// Column of a vertical rule (0 = none).
    pub margin: u16,
}

impl Default for TextAreaOptions {
    fn default() -> TextAreaOptions {
        TextAreaOptions {
            mono: true,
            wrap: false,
            line_numbers: false,
            highlight_line: true,
            read_only: false,
            tab_width: 4,
            insert_spaces: true,
            auto_indent: true,
            auto_close: false,
            show_whitespace: false,
            margin: 0,
        }
    }
}

/// Smallest and largest zoom level ([`TextArea::zoom`]).
const ZOOM_RANGE: (i8, i8) = (-8, 24);

/// What the next paint scrolls into view.
#[derive(Clone, Copy, Debug)]
enum Reveal {
    Caret,
    At { byte: usize, center: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    None,
    /// Selecting with the pointer.
    Text,
    /// Dragging the vertical thumb at this grab offset.
    VBar(i32),
    HBar(i32),
}

/// Multi-line editor: a rope buffer, only the visible lines shaped,
/// optional soft wrap, line-number gutter, current-line band, syntax
/// highlighting, marks and annotations, IME, clipboard and primary
/// selection, drag/double/triple click selection and undo with typing
/// grouping. Colours, fonts and spacing come from `Theme::editor` and
/// [`crate::Theme::syntax`].
///
/// Offsets are byte offsets into the text on `char` boundaries; lines and
/// columns are 0-based and columns count `char`s (see
/// [`TextArea::line_col`]). Events: `Changed` after user edits and
/// undo/redo, `SelectionChanged(id, line)` whenever the caret moves, `Key`
/// for keys the area does not use.
pub struct TextArea {
    doc: Rc<RefCell<Doc>>,
    /// Version of the shared edit log this view has caught up with.
    seen: u64,
    caret: usize,
    anchor: usize,
    /// Horizontal position kept across Up/Down (layout coordinates).
    goal_x: Option<f32>,
    /// Caret last reported with `SelectionChanged`.
    reported: usize,
    /// Selection last given to the primary selection.
    primary: Option<Range<usize>>,
    opts: TextAreaOptions,
    label: Option<String>,
    zoom: i8,

    // scrolling: the first visible line and logical px scrolled into it
    top: usize,
    top_sub: f32,
    scroll_x: f32,
    reveal: Option<Reveal>,
    drag: Drag,

    // layout state
    m: Option<Metrics>,
    g: Geom,
    syn: Option<SynStyles>,
    wrap_key: Option<i32>,
    tab_key: u8,
    cache: HashMap<usize, Line>,
    /// Widest line shaped so far (logical px): the horizontal scroll range.
    max_w_seen: f32,
    /// Highlighting changed from this line on: check cached lines.
    recheck_from: Option<usize>,
    /// Lines drawn by the last paint.
    visible: Range<usize>,
    /// Lines shaped so far (tests assert unchanged lines are not reshaped).
    shaped: usize,

    marks: Vec<(Range<usize>, Mark)>,
    notes: Vec<(usize, String, Tone)>,
    preedit: Option<(String, Option<(usize, usize)>)>,

    /// Caret rectangle of the last paint (logical, window coordinates).
    caret_rect: Rect,
    vbar: Option<(PxRect, Thumb)>,
    hbar: Option<(PxRect, Thumb)>,
}

impl Default for TextArea {
    fn default() -> TextArea {
        TextArea::new()
    }
}

impl TextArea {
    pub fn new() -> TextArea {
        TextArea::with_doc(Rc::new(RefCell::new(Doc::new(""))))
    }

    fn with_doc(doc: Rc<RefCell<Doc>>) -> TextArea {
        let seen = doc.borrow().core.version();
        TextArea {
            doc,
            seen,
            caret: 0,
            anchor: 0,
            goal_x: None,
            reported: 0,
            primary: None,
            opts: TextAreaOptions::default(),
            label: None,
            zoom: 0,
            top: 0,
            top_sub: 0.0,
            scroll_x: 0.0,
            reveal: None,
            drag: Drag::None,
            m: None,
            g: Geom::default(),
            syn: None,
            wrap_key: None,
            tab_key: 0,
            cache: HashMap::new(),
            max_w_seen: 0.0,
            recheck_from: None,
            visible: 0..0,
            shaped: 0,
            marks: Vec::new(),
            notes: Vec::new(),
            preedit: None,
            caret_rect: Rect::default(),
            vbar: None,
            hbar: None,
        }
    }

    // ── options ─────────────────────────────────────────────────────────

    pub fn mono(mut self, on: bool) -> TextArea {
        self.opts.mono = on;
        self
    }
    pub fn wrap(mut self, on: bool) -> TextArea {
        self.opts.wrap = on;
        self
    }
    pub fn line_numbers(mut self, on: bool) -> TextArea {
        self.opts.line_numbers = on;
        self
    }
    pub fn highlight_line(mut self, on: bool) -> TextArea {
        self.opts.highlight_line = on;
        self
    }
    pub fn read_only(mut self, on: bool) -> TextArea {
        self.opts.read_only = on;
        self
    }
    pub fn tab_width(mut self, n: u8) -> TextArea {
        self.opts.tab_width = n.clamp(1, 16);
        self
    }
    pub fn insert_spaces(mut self, on: bool) -> TextArea {
        self.opts.insert_spaces = on;
        self
    }
    pub fn auto_indent(mut self, on: bool) -> TextArea {
        self.opts.auto_indent = on;
        self
    }
    pub fn auto_close(mut self, on: bool) -> TextArea {
        self.opts.auto_close = on;
        self
    }
    pub fn show_whitespace(mut self, on: bool) -> TextArea {
        self.opts.show_whitespace = on;
        self
    }
    pub fn margin(mut self, column: u16) -> TextArea {
        self.opts.margin = column;
        self
    }
    /// The accessible name.
    pub fn label(mut self, l: impl Into<String>) -> TextArea {
        self.label = Some(l.into());
        self
    }

    pub fn options(&self) -> &TextAreaOptions {
        &self.opts
    }

    /// Change the options at runtime (View menu toggles); true if they
    /// differ from the current ones.
    pub fn set_options(&mut self, mut o: TextAreaOptions) -> bool {
        o.tab_width = o.tab_width.clamp(1, 16);
        if o == self.opts {
            return false;
        }
        self.opts = o;
        true
    }

    // ── text ────────────────────────────────────────────────────────────

    /// The whole text.
    pub fn text(&self) -> String {
        self.doc.borrow().core.buf.rope().to_string()
    }

    /// A snapshot of the text: cheap (copy-on-write), `Send`, and
    /// unaffected by later edits — hand it to a worker for saving or
    /// searching.
    pub fn rope(&self) -> ropey::Rope {
        self.doc.borrow().core.buf.rope().clone()
    }

    /// Replace everything: caret and scroll at the start, the undo history
    /// cleared and the text counted as saved.
    pub fn set_text(&mut self, s: &str) {
        self.doc.borrow_mut().reset(s);
        self.sync();
        self.caret = 0;
        self.anchor = 0;
        self.top = 0;
        self.top_sub = 0.0;
        self.scroll_x = 0.0;
        self.max_w_seen = 0.0;
        self.preedit = None;
        self.cache.clear();
        self.recheck_from = None;
    }

    /// Replace `r` by `s` as one undoable step; the selection follows the
    /// text around it.
    pub fn edit(&mut self, r: Range<usize>, s: &str) {
        self.sync();
        let (a, b) = (r.start.min(r.end), r.start.max(r.end));
        let (a, b) = {
            let d = self.doc.borrow();
            (d.core.buf.floor(a), d.core.buf.floor(b))
        };
        let at = |p: usize| map_pos(p, a, b - a, s.len());
        let after = (at(self.caret), at(self.anchor));
        self.change(a..b, s, EditKind::Other, Some(after));
        self.doc.borrow_mut().history.seal();
    }

    /// Run `f`; every edit it makes is one undo step (Replace All).
    pub fn group(&mut self, f: impl FnOnce(&mut TextArea)) {
        self.doc.borrow_mut().history.begin_group();
        f(self);
        self.doc.borrow_mut().history.end_group();
    }

    /// A second view of the same text and undo history (split view). Marks,
    /// annotations and scroll position are the view's own.
    pub fn share_buffer(&self) -> TextArea {
        let mut v = TextArea::with_doc(Rc::clone(&self.doc));
        v.opts = self.opts.clone();
        v.label = self.label.clone();
        v.zoom = self.zoom;
        v.caret = self.caret;
        v.anchor = self.anchor;
        v.top = self.top;
        v
    }

    pub fn len(&self) -> usize {
        self.doc.borrow().core.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn line_count(&self) -> usize {
        self.doc.borrow().core.buf.line_count()
    }

    // ── caret and selection ─────────────────────────────────────────────

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// `(line, column)` of the caret, both 0-based; the column counts chars
    /// (add 1 for "Ln, Col" display).
    pub fn line_col(&self) -> (usize, usize) {
        self.doc.borrow().core.buf.line_col(self.caret)
    }

    /// `(line, column)` of any offset.
    pub fn line_col_of(&self, byte: usize) -> (usize, usize) {
        self.doc.borrow().core.buf.line_col(byte)
    }

    /// The offset of `(line, column)`, clamped to the line.
    pub fn offset_at(&self, line: usize, col: usize) -> usize {
        self.doc.borrow().core.buf.byte_at(line, col)
    }

    /// The selected bytes, ordered (empty at the caret).
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected_text(&self) -> String {
        self.doc.borrow().core.buf.slice(self.selection())
    }

    /// Select `r` (the caret at its end) and show it.
    pub fn select(&mut self, r: Range<usize>) {
        self.sync();
        let (a, b) = {
            let d = self.doc.borrow();
            (d.core.buf.floor(r.start), d.core.buf.floor(r.end))
        };
        self.anchor = a.min(b);
        self.caret = a.max(b);
        self.goal_x = None;
        self.doc.borrow_mut().history.seal();
        self.reveal = Some(Reveal::Caret);
    }

    /// Scroll so `byte` is visible, or in the middle of the view.
    pub fn scroll_to(&mut self, byte: usize, center: bool) {
        self.reveal = Some(Reveal::At { byte, center });
    }

    // ── history ─────────────────────────────────────────────────────────

    /// The text differs from what was last [`TextArea::mark_saved`] (or
    /// set with [`TextArea::set_text`]).
    pub fn is_modified(&self) -> bool {
        !self.doc.borrow().history.is_saved()
    }

    pub fn mark_saved(&mut self) {
        self.doc.borrow_mut().history.mark_saved();
    }

    pub fn can_undo(&self) -> bool {
        self.doc.borrow().history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.doc.borrow().history.can_redo()
    }

    pub fn undo(&mut self) -> bool {
        self.replay(true)
    }

    pub fn redo(&mut self) -> bool {
        self.replay(false)
    }

    fn replay(&mut self, undo: bool) -> bool {
        self.sync();
        let sel = (self.caret, self.anchor);
        let done = self.doc.borrow_mut().replay(undo, sel);
        let Some((c, a)) = done else {
            return false;
        };
        self.sync();
        let d = self.doc.borrow();
        self.caret = d.core.buf.floor(c);
        self.anchor = d.core.buf.floor(a);
        drop(d);
        self.goal_x = None;
        self.reveal = Some(Reveal::Caret);
        true
    }

    // ── decoration ──────────────────────────────────────────────────────

    /// Highlight `h`'s spans (or none). Shared with views made by
    /// [`TextArea::share_buffer`].
    pub fn set_highlighter(&mut self, h: Option<Box<dyn Highlighter>>) {
        let mut d = self.doc.borrow_mut();
        d.core.hl = h;
        d.core.touch(0);
    }

    /// Ranges to mark (search matches, brackets, errors); replaces the
    /// previous marks. Offsets are bytes; they do not follow edits, so set
    /// them again after `Changed`.
    pub fn set_marks(&mut self, mut m: Vec<(Range<usize>, Mark)>) {
        m.sort_by_key(|(r, _)| (r.start, r.end));
        self.marks = m;
    }

    /// Virtual text at the right edge of lines (diagnostics, blame):
    /// `(line, text, tone)`; replaces the previous ones.
    pub fn set_annotations(&mut self, mut a: Vec<(usize, String, Tone)>) {
        a.sort_by_key(|(l, _, _)| *l);
        a.dedup_by_key(|(l, _, _)| *l);
        self.notes = a;
        for l in self.cache.values_mut() {
            l.note = None;
        }
    }

    /// Set the zoom level: the font size is the theme's times 1.1 per step
    /// (0 = the theme size; −8..=24).
    pub fn zoom(&mut self, steps: i8) {
        self.zoom = steps.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
    }

    pub fn zoom_level(&self) -> i8 {
        self.zoom
    }
}

impl Widget for TextArea {
    fn measure(&mut self, cx: &mut MeasureCx<'_>, c: Constraint) -> Measured {
        let look = cx.look(&cx.theme.editor);
        let (w, h) = self.measure_size(cx.text, cx.theme, &look, cx.scale);
        // A wrapping editor can shrink to nothing: it breaks every line to
        // fit, so its minimum content width is 0.
        let w = if self.opts.wrap && c.width == Avail::MinContent {
            0.0
        } else {
            w
        };
        Measured::from((w, h))
    }

    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.paint_area(cx);
    }

    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        self.handle(cx, ev)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self) -> CursorShape {
        CursorShape::Text
    }

    fn invalidate(&mut self) {
        self.m = None;
        self.syn = None;
        self.cache.clear();
    }

    fn access(&self) -> Access {
        Access {
            role: Role::MultilineTextInput,
            label: self.label.clone(),
            value: Some(self.visible_text()),
            ..Access::default()
        }
    }

    fn ime(&self) -> Option<ImeState> {
        self.ime_state()
    }
}
