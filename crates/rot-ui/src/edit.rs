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
    pub(crate) fmt: Option<Box<crate::textarea::RichDelta>>,
}

impl Change {
    fn size(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }

    pub(crate) fn undo_range(&self) -> Range<usize> {
        self.at..self.at + self.inserted.len()
    }

    pub(crate) fn redo_range(&self) -> Range<usize> {
        self.at..self.at + self.removed.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Replay {
    Undo,
    Redo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Group<S> {
    changes: Vec<Change>,
    before: S,
    after: S,
    kind: EditKind,
    batch: usize,
}

impl<S> Group<S> {
    fn size(&self) -> usize {
        self.changes.iter().map(Change::size).sum()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History<S = (usize, usize)> {
    undo: Vec<Group<S>>,
    redo: Vec<Group<S>>,

    bytes: usize,

    sealed: bool,

    saved: Option<(usize, usize)>,
}

impl<S> Default for History<S> {
    fn default() -> History<S> {
        History {
            undo: Vec::new(),
            redo: Vec::new(),
            bytes: 0,
            sealed: false,
            saved: Some((0, 0)),
        }
    }
}

impl<S: Clone> History<S> {
    const MAX_STEPS: usize = 1000;
    const MAX_BYTES: usize = 16 << 20;

    fn position(&self) -> (usize, usize) {
        (
            self.undo.len(),
            self.undo.last().map_or(0, |g| g.changes.len()),
        )
    }

    pub(crate) fn record(&mut self, changes: Vec<Change>, kind: EditKind, before: S, after: S) {
        if changes.is_empty() {
            return;
        }
        if self.saved.is_some_and(|(n, _)| n > self.undo.len()) {
            self.saved = None;
        }
        self.redo.clear();
        let batch = changes.len();
        let size: usize = changes.iter().map(Change::size).sum();
        let joins = self.joins_last(&changes, kind);
        match self.undo.last_mut() {
            Some(g) if joins => {
                g.changes.extend(changes);
                g.after = after;
                g.batch = batch;
            }
            _ => self.undo.push(Group {
                changes,
                before,
                after,
                kind,
                batch,
            }),
        }
        self.sealed = false;
        self.bytes += size;
        while (self.undo.len() > Self::MAX_STEPS || self.bytes > Self::MAX_BYTES)
            && self.undo.len() > 1
        {
            let g = self.undo.remove(0);
            self.bytes -= g.size();
            self.saved = match self.saved {
                Some((n, k)) if n > 1 => Some((n - 1, k)),
                Some((1, _)) => Some((0, 0)),
                _ => None,
            };
        }
    }

    fn joins_last(&self, changes: &[Change], kind: EditKind) -> bool {
        if self.sealed || kind == EditKind::Other {
            return false;
        }
        let Some(g) = self.undo.last() else {
            return false;
        };
        if g.kind != kind || g.batch != changes.len() {
            return false;
        }
        let (Some(p), [c]) = (g.changes.last(), changes) else {
            return true;
        };
        match kind {
            EditKind::Typing => {
                p.at + p.inserted.len() == c.at
                    && !(p.inserted.ends_with(char::is_whitespace)
                        && !c.inserted.starts_with(char::is_whitespace))
            }
            EditKind::Erase => c.at + c.removed.len() == p.at || c.at == p.at,
            EditKind::Other => false,
        }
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

    pub fn mark_saved(&mut self) {
        self.saved = Some(self.position());
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.position())
    }

    pub(crate) fn replay(&mut self, dir: Replay, mut f: impl FnMut(&Change)) -> Option<S> {
        let (from, to) = match dir {
            Replay::Undo => (&mut self.undo, &mut self.redo),
            Replay::Redo => (&mut self.redo, &mut self.undo),
        };
        let g = from.pop()?;
        let sel = match dir {
            Replay::Undo => {
                g.changes.iter().rev().for_each(&mut f);
                g.before.clone()
            }
            Replay::Redo => {
                g.changes.iter().for_each(&mut f);
                g.after.clone()
            }
        };
        to.push(g);
        self.sealed = true;
        Some(sel)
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
        self.replay(Replay::Undo)
    }

    pub fn redo(&mut self) -> bool {
        self.replay(Replay::Redo)
    }

    fn replay(&mut self, dir: Replay) -> bool {
        let text = &mut self.text;
        let done = self.history.replay(dir, |c| {
            let (r, s) = match dir {
                Replay::Undo => (c.undo_range(), &c.removed),
                Replay::Redo => (c.redo_range(), &c.inserted),
            };
            if r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end)
            {
                text.replace_range(r, s);
            }
        });
        let Some((caret, anchor)) = done else {
            return false;
        };
        self.caret = self.fix(caret);
        self.anchor = self.fix(anchor);
        true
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
            self.history.record(
                vec![Change {
                    at: r.start,
                    removed,
                    inserted: s.to_string(),
                    fmt: None,
                }],
                kind,
                before,
                (self.caret, self.anchor),
            );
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
