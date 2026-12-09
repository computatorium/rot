use std::ops::Range;

use rot_text::{next_grapheme, next_word, prev_grapheme, prev_word};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEdit {
    text: String,

    caret: usize,

    anchor: usize,

    pub max_len: Option<usize>,
    history: History,

    secret: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,

    Erase,

    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) at: usize,
    pub(crate) removed: String,
    pub(crate) inserted: String,
    pub(crate) sel_before: (usize, usize),
    pub(crate) sel_after: (usize, usize),
    pub(crate) kind: EditKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    undo: Vec<Vec<Change>>,
    redo: Vec<Vec<Change>>,

    bytes: usize,

    sealed: bool,

    group_depth: u32,

    group_open: bool,

    saved: Option<(usize, usize)>,
}

impl Default for History {
    fn default() -> History {
        History {
            undo: Vec::new(),
            redo: Vec::new(),
            bytes: 0,
            sealed: false,
            group_depth: 0,
            group_open: false,
            saved: Some((0, 0)),
        }
    }
}

impl History {
    const MAX_STEPS: usize = 1000;
    const MAX_BYTES: usize = 16 << 20;

    fn position(&self) -> (usize, usize) {
        (self.undo.len(), self.undo.last().map_or(0, Vec::len))
    }

    pub(crate) fn record(&mut self, c: Change) {
        if self.saved.is_some_and(|(n, _)| n > self.undo.len()) {
            self.saved = None;
        }
        self.redo.clear();
        let size = c.removed.len() + c.inserted.len();
        let grouped = self.group_depth > 0;
        let joins = if grouped {
            self.group_open && !self.undo.is_empty()
        } else {
            self.joins_last(&c)
        };
        if joins && let Some(g) = self.undo.last_mut() {
            g.push(c);
        } else {
            self.undo.push(vec![c]);
        }
        self.group_open = grouped;
        self.sealed = false;
        self.bytes += size;
        while (self.undo.len() > Self::MAX_STEPS || self.bytes > Self::MAX_BYTES)
            && self.undo.len() > 1
        {
            let g = self.undo.remove(0);
            self.bytes -= g
                .iter()
                .map(|c| c.removed.len() + c.inserted.len())
                .sum::<usize>();
            self.saved = match self.saved {
                Some((n, k)) if n > 1 => Some((n - 1, k)),
                Some((1, _)) => Some((0, 0)),
                _ => None,
            };
        }
    }

    fn joins_last(&self, c: &Change) -> bool {
        !self.sealed
            && c.kind != EditKind::Other
            && self.undo.last().and_then(|g| g.last()).is_some_and(|p| {
                p.kind == c.kind
                    && match c.kind {
                        EditKind::Typing => {
                            p.at + p.inserted.len() == c.at
                                && !(p.inserted.ends_with(char::is_whitespace)
                                    && !c.inserted.starts_with(char::is_whitespace))
                        }

                        EditKind::Erase => c.at + c.removed.len() == p.at || c.at == p.at,
                        EditKind::Other => false,
                    }
            })
    }

    pub fn seal(&mut self) {
        self.sealed = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        *self = History::default();
    }

    pub(crate) fn begin_group(&mut self) {
        self.group_depth += 1;
    }

    pub(crate) fn end_group(&mut self) {
        self.group_depth = self.group_depth.saturating_sub(1);
        if self.group_depth == 0 {
            self.group_open = false;
            self.sealed = true;
        }
    }

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.position());
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.position())
    }
}

pub(crate) trait Replace {
    fn replace(&mut self, r: Range<usize>, s: &str);
    fn set_selection(&mut self, caret: usize, anchor: usize);
}

impl History {
    pub(crate) fn undo_on(&mut self, t: &mut impl Replace) -> bool {
        let Some(g) = self.undo.pop() else {
            return false;
        };
        for c in g.iter().rev() {
            t.replace(c.at..c.at + c.inserted.len(), &c.removed);
            t.set_selection(c.sel_before.0, c.sel_before.1);
        }
        self.redo.push(g);
        self.sealed = true;
        true
    }

    pub(crate) fn redo_on(&mut self, t: &mut impl Replace) -> bool {
        let Some(g) = self.redo.pop() else {
            return false;
        };
        for c in &g {
            t.replace(c.at..c.at + c.removed.len(), &c.inserted);
            t.set_selection(c.sel_after.0, c.sel_after.1);
        }
        self.undo.push(g);
        self.sealed = true;
        true
    }
}

struct Raw<'a> {
    text: &'a mut String,
    caret: &'a mut usize,
    anchor: &'a mut usize,
}

impl Replace for Raw<'_> {
    fn replace(&mut self, r: Range<usize>, s: &str) {
        self.text.replace_range(r, s);
    }
    fn set_selection(&mut self, caret: usize, anchor: usize) {
        *self.caret = caret;
        *self.anchor = anchor;
    }
}

pub fn wipe(s: String) {
    let mut b = s.into_bytes();
    b.fill(0);
    std::hint::black_box(&b);
}

impl Drop for TextEdit {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.text));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    PrevGrapheme,
    NextGrapheme,
    PrevWord,
    NextWord,
    Start,
    End,
}

impl TextEdit {
    pub fn new(text: impl Into<String>) -> TextEdit {
        let text = text.into();
        let n = text.len();
        TextEdit {
            text,
            caret: n,
            anchor: n,
            max_len: None,
            history: History::default(),
            secret: false,
        }
    }

    pub fn secret(mut self) -> TextEdit {
        self.secret = true;
        self.history.clear();
        self
    }

    pub fn undo(&mut self) -> bool {
        let mut raw = Raw {
            text: &mut self.text,
            caret: &mut self.caret,
            anchor: &mut self.anchor,
        };
        self.history.undo_on(&mut raw)
    }

    pub fn redo(&mut self) -> bool {
        let mut raw = Raw {
            text: &mut self.text,
            caret: &mut self.caret,
            anchor: &mut self.anchor,
        };
        self.history.redo_on(&mut raw)
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    fn change(&mut self, r: Range<usize>, s: &str, kind: EditKind) {
        let before = (self.caret, self.anchor);
        let removed = self.text[r.clone()].to_string();
        self.text.replace_range(r.clone(), s);
        self.caret = r.start + s.len();
        self.anchor = self.caret;
        if !self.secret {
            self.history.record(Change {
                at: r.start,
                removed,
                inserted: s.to_string(),
                sel_before: before,
                sel_after: (self.caret, self.anchor),
                kind,
            });
        } else {
            wipe(removed);
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn set_text(&mut self, t: impl Into<String>) {
        wipe(std::mem::replace(&mut self.text, t.into()));
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.history.clear();
    }

    fn fix(&self, i: usize) -> usize {
        let mut i = i.min(self.text.len());
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    pub fn set_caret(&mut self, i: usize, extend: bool) {
        self.history.seal();
        self.caret = self.fix(i);
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn select(&mut self, r: Range<usize>) {
        self.history.seal();
        self.anchor = self.fix(r.start);
        self.caret = self.fix(r.end);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    pub fn select_word_at(&mut self, i: usize) {
        let i = self.fix(i);
        let end = next_word(&self.text, i);
        let start = prev_word(&self.text, end);
        if start <= i && i <= end && start < end {
            self.select(start..end);
        } else {
            self.set_caret(i, false);
        }
    }

    pub fn step(&mut self, s: Step, extend: bool) {
        if !extend && self.has_selection() {
            let r = self.selection();
            match s {
                Step::PrevGrapheme | Step::PrevWord => return self.set_caret(r.start, false),
                Step::NextGrapheme | Step::NextWord => return self.set_caret(r.end, false),
                _ => {}
            }
        }
        let t = &self.text;
        let i = match s {
            Step::PrevGrapheme => prev_grapheme(t, self.caret),
            Step::NextGrapheme => next_grapheme(t, self.caret),
            Step::PrevWord => prev_word(t, self.caret),
            Step::NextWord => next_word(t, self.caret),
            Step::Start => 0,
            Step::End => t.len(),
        };
        self.set_caret(i, extend);
    }

    pub fn insert(&mut self, s: &str) -> bool {
        self.insert_as(s, EditKind::Typing)
    }

    pub fn paste(&mut self, s: &str) -> bool {
        self.insert_as(s, EditKind::Other)
    }

    fn insert_as(&mut self, s: &str, kind: EditKind) -> bool {
        let r = self.selection();
        let mut s = s;
        if let Some(max) = self.max_len {
            let room = max.saturating_sub(self.text.len() - r.len());
            if s.len() > room {
                let mut cut = room;
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                s = &s[..cut];
            }
        }
        if s.is_empty() && r.is_empty() {
            return false;
        }

        let kind = if r.is_empty() { kind } else { EditKind::Other };
        self.change(r, s, kind);
        true
    }

    pub fn backspace(&mut self, word: bool) -> bool {
        let kind = if self.has_selection() || word {
            EditKind::Other
        } else {
            EditKind::Erase
        };
        if !self.has_selection() {
            let p = if word {
                prev_word(&self.text, self.caret)
            } else {
                prev_grapheme(&self.text, self.caret)
            };
            self.anchor = p;
        }
        self.delete_selection(kind)
    }

    pub fn delete(&mut self, word: bool) -> bool {
        let kind = if self.has_selection() || word {
            EditKind::Other
        } else {
            EditKind::Erase
        };
        if !self.has_selection() {
            let n = if word {
                next_word(&self.text, self.caret)
            } else {
                next_grapheme(&self.text, self.caret)
            };
            self.anchor = n;
        }
        self.delete_selection(kind)
    }

    pub fn cut(&mut self) -> bool {
        self.delete_selection(EditKind::Other)
    }

    fn delete_selection(&mut self, kind: EditKind) -> bool {
        let r = self.selection();
        if r.is_empty() {
            return false;
        }
        self.change(r, "", kind);
        true
    }

    pub fn delete_surrounding(&mut self, before: usize, after: usize) -> bool {
        let s = self.fix(self.caret.saturating_sub(before));
        let e = self.fix(self.caret + after);
        self.anchor = s;
        self.caret = e;
        self.delete_selection(EditKind::Other)
    }
}
