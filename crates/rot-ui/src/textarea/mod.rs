mod buffer;
mod complete;
mod doc;
mod input;
mod lines;
mod ops;
mod paint;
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
pub use ops::{Case, SortOpts};
use view::{Geom, Metrics};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Match,

    CurrentMatch,

    Bracket,

    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextAreaOptions {
    pub mono: bool,

    pub wrap: bool,
    pub line_numbers: bool,

    pub highlight_line: bool,
    pub read_only: bool,

    pub tab_width: u8,

    pub insert_spaces: bool,

    pub tab_indents: bool,

    pub auto_indent: bool,

    pub auto_close: bool,
    pub show_whitespace: bool,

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
            tab_indents: false,
            auto_indent: true,
            auto_close: false,
            show_whitespace: false,
            margin: 0,
        }
    }
}

const ZOOM_RANGE: (i8, i8) = (-8, 24);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reveal {
    Caret,
    At { byte: usize, center: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    None,

    Text,

    VBar(i32),
    HBar(i32),
}

pub struct TextArea {
    doc: Rc<RefCell<Doc>>,

    seen: u64,
    caret: usize,
    anchor: usize,

    goal_x: Option<f32>,

    reported: usize,

    primary: Option<Range<usize>>,
    opts: TextAreaOptions,
    label: Option<String>,
    zoom: i8,

    top: usize,
    top_sub: f32,
    scroll_x: f32,
    reveal: Option<Reveal>,
    drag: Drag,

    m: Option<Metrics>,
    g: Geom,
    syn: Option<SynStyles>,
    wrap_key: Option<i32>,
    tab_key: u8,
    cache: HashMap<usize, Line>,

    max_w_seen: f32,

    recheck_from: Option<usize>,

    visible: Range<usize>,

    shaped: usize,

    marks: Vec<(Range<usize>, Mark)>,
    notes: Vec<(usize, String, Tone)>,
    pending: Option<(Vec<String>, Range<usize>)>,
    preedit: Option<(String, Option<(usize, usize)>)>,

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
            pending: None,
            preedit: None,
            caret_rect: Rect::default(),
            vbar: None,
            hbar: None,
        }
    }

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

    pub fn label(mut self, l: impl Into<String>) -> TextArea {
        self.label = Some(l.into());
        self
    }

    pub fn options(&self) -> &TextAreaOptions {
        &self.opts
    }

    pub fn set_options(&mut self, mut o: TextAreaOptions) -> bool {
        o.tab_width = o.tab_width.clamp(1, 16);
        if o == self.opts {
            return false;
        }
        self.opts = o;
        true
    }

    pub fn text(&self) -> String {
        self.doc.borrow().core.buf.rope().to_string()
    }

    pub fn rope(&self) -> ropey::Rope {
        self.doc.borrow().core.buf.rope().clone()
    }

    pub fn set_text(&mut self, s: &str) -> bool {
        let fresh = self.caret == 0
            && self.anchor == 0
            && self.top == 0
            && self.top_sub == 0.0
            && self.scroll_x == 0.0
            && self.preedit.is_none()
            && !self.is_modified();
        if fresh && self.doc.borrow().core.buf.rope() == s {
            return false;
        }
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
        true
    }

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

    pub fn group(&mut self, f: impl FnOnce(&mut TextArea)) {
        self.doc.borrow_mut().history.begin_group();
        f(self);
        self.doc.borrow_mut().history.end_group();
    }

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

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn line_col(&self) -> (usize, usize) {
        self.doc.borrow().core.buf.line_col(self.caret)
    }

    pub fn line_col_of(&self, byte: usize) -> (usize, usize) {
        self.doc.borrow().core.buf.line_col(byte)
    }

    pub fn offset_at(&self, line: usize, col: usize) -> usize {
        self.doc.borrow().core.buf.byte_at(line, col)
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected_text(&self) -> String {
        self.doc.borrow().core.buf.slice(self.selection())
    }

    pub fn select(&mut self, r: Range<usize>) -> bool {
        self.sync();
        let before = (self.anchor, self.caret, self.reveal);
        let (a, b) = {
            let d = self.doc.borrow();
            (d.core.buf.floor(r.start), d.core.buf.floor(r.end))
        };
        self.anchor = a.min(b);
        self.caret = a.max(b);
        self.goal_x = None;
        self.doc.borrow_mut().history.seal();
        self.reveal = Some(Reveal::Caret);
        before != (self.anchor, self.caret, self.reveal)
    }

    pub fn top_line(&self) -> usize {
        self.top
    }

    pub fn set_top_line(&mut self, line: usize) {
        self.sync();
        self.top = line.min(self.line_count() - 1);
        self.top_sub = 0.0;
        self.reveal = None;
    }

    pub fn scroll_to(&mut self, byte: usize, center: bool) -> bool {
        let r = Some(Reveal::At { byte, center });
        std::mem::replace(&mut self.reveal, r) != r
    }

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

    pub fn set_highlighter(&mut self, h: Option<Box<dyn Highlighter>>) -> bool {
        let mut d = self.doc.borrow_mut();
        if d.core.hl.is_none() && h.is_none() {
            return false;
        }
        d.core.hl = h;
        d.core.touch(0);
        true
    }

    pub fn set_marks(&mut self, mut m: Vec<(Range<usize>, Mark)>) -> bool {
        m.sort_by_key(|(r, _)| (r.start, r.end));
        if self.marks == m {
            return false;
        }
        self.marks = m;
        true
    }

    pub fn set_annotations(&mut self, mut a: Vec<(usize, String, Tone)>) -> bool {
        a.sort_by_key(|(l, _, _)| *l);
        a.dedup_by_key(|(l, _, _)| *l);
        if self.notes == a {
            return false;
        }
        self.notes = a;
        for l in self.cache.values_mut() {
            l.note = None;
        }
        true
    }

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
