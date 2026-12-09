//! Text editing model: text, caret and selection, independent of layout,
//! drawing and input devices. Shared by every text widget (single-line
//! now; the multi-line editor reuses it with layout-driven line motions).
//!
//! Indices are byte offsets on grapheme boundaries. Logical steps
//! (backspace, delete, Ctrl+Left/Right) use Unicode segmentation; visual
//! steps (Left/Right in bidi text) come from the layout via
//! [`TextEdit::set_caret`].

use std::ops::Range;

use rot_text::{next_grapheme, next_word, prev_grapheme, prev_word};

// ROT-GAP(ui-rich-text): no undo/redo history yet (needed by the
// multi-line editor and expected in single-line fields too).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextEdit {
    text: String,
    /// Moving end of the selection (the caret).
    caret: usize,
    /// Fixed end; equal to `caret` when nothing is selected.
    anchor: usize,
    /// Maximum length in bytes (`None` = unlimited).
    pub max_len: Option<usize>,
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

    /// Replace the whole text; caret at the end. The old text is
    /// overwritten (it may have been a secret).
    pub fn set_text(&mut self, t: impl Into<String>) {
        wipe(std::mem::replace(&mut self.text, t.into()));
        self.caret = self.text.len();
        self.anchor = self.caret;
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
        self.caret = self.fix(i);
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn select(&mut self, r: Range<usize>) {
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

    /// Replace the selection with `s` (insert at the caret). Returns false
    /// if nothing changed (e.g. length limit).
    pub fn insert(&mut self, s: &str) -> bool {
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
        self.text.replace_range(r.clone(), s);
        self.caret = r.start + s.len();
        self.anchor = self.caret;
        true
    }

    /// Delete the selection, or the grapheme (word with `word`) before the caret.
    pub fn backspace(&mut self, word: bool) -> bool {
        if !self.has_selection() {
            let p = if word {
                prev_word(&self.text, self.caret)
            } else {
                prev_grapheme(&self.text, self.caret)
            };
            self.anchor = p;
        }
        self.delete_selection()
    }

    /// Delete the selection, or the grapheme (word with `word`) after the caret.
    pub fn delete(&mut self, word: bool) -> bool {
        if !self.has_selection() {
            let n = if word {
                next_word(&self.text, self.caret)
            } else {
                next_grapheme(&self.text, self.caret)
            };
            self.anchor = n;
        }
        self.delete_selection()
    }

    fn delete_selection(&mut self) -> bool {
        let r = self.selection();
        if r.is_empty() {
            return false;
        }
        self.text.replace_range(r.clone(), "");
        self.caret = r.start;
        self.anchor = r.start;
        true
    }

    /// Delete `before` bytes before and `after` bytes after the caret
    /// (text-input-v3 `delete_surrounding_text`), clamped to boundaries.
    pub fn delete_surrounding(&mut self, before: usize, after: usize) -> bool {
        let s = self.fix(self.caret.saturating_sub(before));
        let e = self.fix(self.caret + after);
        self.select(s..e);
        self.delete_selection()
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
    fn surrounding_deletion_is_clamped() {
        let mut e = TextEdit::new("漢字abc");
        e.set_caret(7, false);
        assert!(e.delete_surrounding(2, 1));
        // Byte 5 is inside 字: clamped back to its start.
        assert_eq!(e.text(), "漢c");
    }
}
