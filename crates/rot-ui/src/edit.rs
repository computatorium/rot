//! Text editing model: text, caret and selection, independent of layout,
//! drawing and input devices, and the undo [`History`] shared by every text
//! widget (the single-line [`TextEdit`] and the rope-backed `TextArea`).
//!
//! Indices are byte offsets on grapheme boundaries. Logical steps
//! (backspace, delete, Ctrl+Left/Right) use Unicode segmentation; visual
//! steps (Left/Right in bidi text) come from the layout via
//! [`TextEdit::set_caret`].

use std::ops::Range;

use rot_text::{next_grapheme, next_word, prev_grapheme, prev_word};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEdit {
    text: String,
    /// Moving end of the selection (the caret).
    caret: usize,
    /// Fixed end; equal to `caret` when nothing is selected.
    anchor: usize,
    /// Maximum length in bytes (`None` = unlimited).
    pub max_len: Option<usize>,
    history: History,
    /// Secrets keep no history (nothing to undo into memory).
    secret: bool,
}

/// What kind of change an edit is, for grouping undo steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Typed text: consecutive typing within a word is one undo step.
    Typing,
    /// Deleting single characters backwards/forwards: grouped like typing.
    Erase,
    /// Paste, cut, drop, IME commit, replace: always its own step.
    Other,
}

/// One reversible change: at byte `at`, `removed` was replaced by
/// `inserted`; caret/anchor before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) at: usize,
    pub(crate) removed: String,
    pub(crate) inserted: String,
    pub(crate) sel_before: (usize, usize),
    pub(crate) sel_after: (usize, usize),
    pub(crate) kind: EditKind,
}

/// Undo/redo history of a text: bounded, grouping typing into words, with
/// explicit groups (many changes, one step) and a saved marker for
/// "modified" state. The text it replays on is anything implementing
/// [`Replace`]. Shared by [`TextEdit`] and the multi-line `TextArea`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History {
    undo: Vec<Vec<Change>>,
    redo: Vec<Vec<Change>>,
    /// Bytes held by all steps (bounded by [`History::MAX_BYTES`]).
    bytes: usize,
    /// The next change starts a new step.
    sealed: bool,
    /// Nesting depth of [`History::begin_group`].
    group_depth: u32,
    /// The open group already has its first change.
    group_open: bool,
    /// The state at the last save as `(steps, changes in the last step)`;
    /// `None` once it can no longer be reached by undo/redo.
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

    /// Where the text is now: steps and the size of the last one.
    fn position(&self) -> (usize, usize) {
        (self.undo.len(), self.undo.last().map_or(0, Vec::len))
    }

    pub(crate) fn record(&mut self, c: Change) {
        // A saved state that only redo could reach is gone with it.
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

    /// Whether `c` continues the last step (typing within a word, erasing
    /// in one direction).
    fn joins_last(&self, c: &Change) -> bool {
        !self.sealed
            && c.kind != EditKind::Other
            && self.undo.last().and_then(|g| g.last()).is_some_and(|p| {
                p.kind == c.kind
                    && match c.kind {
                        // Typing continues where the last insert ended and
                        // a word ends at whitespace.
                        EditKind::Typing => {
                            p.at + p.inserted.len() == c.at
                                && !(p.inserted.ends_with(char::is_whitespace)
                                    && !c.inserted.starts_with(char::is_whitespace))
                        }
                        // Backspace ends where it began; Delete stays put.
                        EditKind::Erase => c.at + c.removed.len() == p.at || c.at == p.at,
                        EditKind::Other => false,
                    }
            })
    }

    /// End the current step (caret moved, focus changed): the next change
    /// starts a new one.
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

    /// Start a group: every change until the matching [`History::end_group`]
    /// is one undo step. Groups nest.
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

    /// The text as it is now is the saved one.
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.position());
    }

    /// Whether the text is as it was at the last [`History::mark_saved`]
    /// (or creation).
    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.position())
    }
}

/// A text the history can replay on.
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

/// Overwrite a string's bytes with zeros before it is freed.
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

/// Logical caret motions.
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

    /// A secret: no undo history is kept.
    pub fn secret(mut self) -> TextEdit {
        self.secret = true;
        self.history.clear();
        self
    }

    /// Undo the last step; false if there is none.
    pub fn undo(&mut self) -> bool {
        let mut raw = Raw {
            text: &mut self.text,
            caret: &mut self.caret,
            anchor: &mut self.anchor,
        };
        self.history.undo_on(&mut raw)
    }

    /// Redo the last undone step; false if there is none.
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

    /// Replace `r` by `s` as one recorded change of `kind`; caret after it.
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

    /// Selected byte range (ordered).
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Replace the whole text; caret at the end; the history is cleared.
    /// The old text is overwritten (it may have been a secret).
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

    /// Put the caret at `i`; keep the anchor when `extend`.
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

    /// Select the word around byte `i` (double click).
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

    /// Move by a logical step. Without `extend`, a selection collapses to
    /// its start/end edge first (like every common toolkit).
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

    /// Type `s` over the selection (grouped into words for undo). Returns
    /// false if nothing changed (e.g. length limit).
    pub fn insert(&mut self, s: &str) -> bool {
        self.insert_as(s, EditKind::Typing)
    }

    /// Paste (or drop, or IME-commit) `s` over the selection: its own
    /// undo step.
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
        // Typing over a selection is a step of its own.
        let kind = if r.is_empty() { kind } else { EditKind::Other };
        self.change(r, s, kind);
        true
    }

    /// Delete the selection, or the grapheme (word with `word`) before the caret.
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

    /// Delete the selection, or the grapheme (word with `word`) after the caret.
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

    /// Delete the selection (cut) as its own undo step.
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

    /// Delete `before` bytes before and `after` bytes after the caret
    /// (text-input-v3 `delete_surrounding_text`), clamped to boundaries.
    pub fn delete_surrounding(&mut self, before: usize, after: usize) -> bool {
        let s = self.fix(self.caret.saturating_sub(before));
        let e = self.fix(self.caret + after);
        self.anchor = s;
        self.caret = e;
        self.delete_selection(EditKind::Other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_replaces_selection_and_moves_caret() {
        let mut e = TextEdit::new("hello world");
        e.select(0..5);
        assert!(e.insert("bye"));
        assert_eq!(e.text(), "bye world");
        assert_eq!(e.caret(), 3);
        assert!(!e.has_selection());
    }

    #[test]
    fn backspace_and_delete_remove_whole_graphemes() {
        let mut e = TextEdit::new("ae\u{301}👍🏽");
        assert!(e.backspace(false));
        assert_eq!(e.text(), "ae\u{301}");
        assert!(e.backspace(false));
        assert_eq!(e.text(), "a");
        e.set_caret(0, false);
        assert!(e.delete(false));
        assert_eq!(e.text(), "");
        assert!(!e.backspace(false));
        assert!(!e.delete(false));
    }

    #[test]
    fn word_steps_and_word_deletion() {
        let mut e = TextEdit::new("open the  file");
        e.step(Step::PrevWord, false);
        assert_eq!(e.caret(), 10);
        e.step(Step::PrevWord, true);
        assert_eq!(e.selected_text(), "the  ");
        e.step(Step::NextWord, false);
        assert_eq!(e.caret(), 10, "collapses to the selection end");
        assert!(e.backspace(true));
        assert_eq!(e.text(), "open file");
        e.step(Step::Start, false);
        assert!(e.delete(true));
        assert_eq!(e.text(), " file");
    }

    #[test]
    fn collapsing_and_select_word() {
        let mut e = TextEdit::new("alpha beta");
        e.select(2..8);
        e.step(Step::PrevGrapheme, false);
        assert_eq!((e.caret(), e.anchor()), (2, 2));
        e.select_word_at(7);
        assert_eq!(e.selected_text(), "beta");
        e.select_all();
        assert_eq!(e.selected_text(), "alpha beta");
    }

    #[test]
    fn max_len_truncates_on_char_boundary() {
        let mut e = TextEdit::new("ab");
        e.max_len = Some(4);
        assert!(!e.insert("漢字"), "a 3-byte char does not fit in 2 bytes");
        assert_eq!(e.text(), "ab");
        assert!(e.insert("c"));
        assert_eq!(e.text(), "abc");
    }

    #[test]
    fn undo_groups_words_and_restores_the_caret() {
        let mut e = TextEdit::new("");
        for c in "hello world".chars() {
            e.insert(&c.to_string());
        }
        e.backspace(false);
        e.backspace(false);
        assert_eq!(e.text(), "hello wor");
        assert!(e.undo(), "the two backspaces");
        assert_eq!(e.text(), "hello world");
        assert!(e.undo(), "the second word");
        assert_eq!(e.text(), "hello ");
        assert_eq!(e.caret(), 6);
        assert!(e.undo());
        assert_eq!(e.text(), "");
        assert!(!e.undo());
        assert!(e.redo() && e.redo());
        assert_eq!(e.text(), "hello world");
        // A paste over a selection is one step; the selection comes back.
        e.select(0..5);
        e.paste("bye");
        assert_eq!(e.text(), "bye world");
        assert!(e.undo());
        assert_eq!((e.text(), e.selection()), ("hello world", 0..5));
        // Moving the caret ends a typing step; new edits drop the redo.
        e.set_caret(11, false);
        e.insert("!");
        e.set_caret(0, false);
        e.insert(">");
        assert!(e.undo());
        assert_eq!(e.text(), "hello world!");
        e.insert("x");
        assert!(!e.redo());
        // Secrets keep nothing.
        let mut s = TextEdit::new("").secret();
        s.insert("pw");
        assert!(!s.undo());
    }

    #[test]
    fn surrounding_deletion_is_clamped() {
        let mut e = TextEdit::new("漢字abc");
        e.set_caret(7, false);
        assert!(e.delete_surrounding(2, 1));
        // Byte 5 is inside 字: clamped back to its start.
        assert_eq!(e.text(), "漢c");
    }
}
