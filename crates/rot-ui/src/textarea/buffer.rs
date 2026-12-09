//! The text of a [`super::TextArea`]: a rope addressed by byte offsets,
//! with the mapping between offsets and lines/columns.
//!
//! Lines end at LF, CRLF or a lone CR; a final terminator opens one more
//! (empty) line, as in every editor. A line's *content* excludes its
//! terminator. Columns count `char`s from the line start. Every offset a
//! method returns is on a `char` boundary; offsets passed in are clamped to
//! the text and floored to a boundary.

use std::ops::Range;

use ropey::Rope;
use rot_text::{next_grapheme, next_word, prev_grapheme, prev_word};

#[derive(Clone, Debug, Default)]
pub(crate) struct Buffer {
    rope: Rope,
}

impl Buffer {
    pub(crate) fn from_str(s: &str) -> Buffer {
        Buffer {
            rope: Rope::from_str(s),
        }
    }

    pub(crate) fn rope(&self) -> &Rope {
        &self.rope
    }

    pub(crate) fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    /// Number of lines (at least 1).
    pub(crate) fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// The offset floored to a `char` boundary and clamped to the text.
    pub(crate) fn floor(&self, b: usize) -> usize {
        let b = b.min(self.len());
        self.rope.char_to_byte(self.rope.byte_to_char(b))
    }

    pub(crate) fn slice(&self, r: Range<usize>) -> String {
        let (s, e) = (self.floor(r.start), self.floor(r.end));
        if e <= s {
            return String::new();
        }
        self.rope.byte_slice(s..e).to_string()
    }

    pub(crate) fn replace(&mut self, r: Range<usize>, s: &str) {
        let a = self.rope.byte_to_char(self.floor(r.start));
        let b = self.rope.byte_to_char(self.floor(r.end)).max(a);
        if b > a {
            self.rope.remove(a..b);
        }
        if !s.is_empty() {
            self.rope.insert(a, s);
        }
    }

    // ── lines ───────────────────────────────────────────────────────────

    /// The line holding byte `b` (the end of the text is on the last line).
    pub(crate) fn line_of(&self, b: usize) -> usize {
        self.rope.byte_to_line(b.min(self.len()))
    }

    pub(crate) fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line.min(self.line_count()))
    }

    /// End of the line's content (before its terminator).
    pub(crate) fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        if line + 1 >= self.line_count() {
            return self.len();
        }
        let mut e = self.line_start(line + 1);
        let c = self.rope.byte_to_char(e);
        if c > 0 && self.rope.char(c - 1) == '\n' {
            e -= 1;
            if c > 1 && self.rope.char(c - 2) == '\r' {
                e -= 1;
            }
        } else if c > 0 && self.rope.char(c - 1) == '\r' {
            e -= 1;
        }
        e
    }

    /// Start of the next line, or the end of the text on the last line.
    pub(crate) fn line_next(&self, line: usize) -> usize {
        self.line_start(line + 1)
    }

    pub(crate) fn line_range(&self, line: usize) -> Range<usize> {
        self.line_start(line)..self.line_end(line)
    }

    pub(crate) fn line_text(&self, line: usize) -> String {
        self.slice(self.line_range(line))
    }

    /// `(line, column)` of byte `b`; the column counts chars.
    pub(crate) fn line_col(&self, b: usize) -> (usize, usize) {
        let b = self.floor(b);
        let line = self.line_of(b);
        let ls = self.line_start(line);
        let col = self.rope.byte_to_char(b) - self.rope.byte_to_char(ls);
        (line, col)
    }

    /// Byte offset of `(line, col)`, clamped to the line's content.
    pub(crate) fn byte_at(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        let ls = self.rope.byte_to_char(self.line_start(line));
        let le = self.rope.byte_to_char(self.line_end(line));
        self.rope.char_to_byte((ls + col).min(le))
    }

    pub(crate) fn char_at(&self, b: usize) -> Option<char> {
        let b = self.floor(b);
        (b < self.len()).then(|| self.rope.char(self.rope.byte_to_char(b)))
    }

    pub(crate) fn char_before(&self, b: usize) -> Option<char> {
        let c = self.rope.byte_to_char(self.floor(b));
        (c > 0).then(|| self.rope.char(c - 1))
    }

    /// The whitespace (spaces and tabs) a line starts with.
    pub(crate) fn indent_range(&self, line: usize) -> Range<usize> {
        let s = self.line_start(line);
        let end = self.line_end(line);
        let mut e = s;
        while e < end && self.char_at(e).is_some_and(|c| c == ' ' || c == '\t') {
            e += 1;
        }
        s..e
    }

    // ── logical steps ───────────────────────────────────────────────────

    /// Previous grapheme boundary; at a line start, the end of the previous
    /// line (a CRLF is one step).
    pub(crate) fn prev_grapheme(&self, b: usize) -> usize {
        let b = self.floor(b);
        let line = self.line_of(b);
        let ls = self.line_start(line);
        if b == ls {
            return if line == 0 {
                0
            } else {
                self.line_end(line - 1)
            };
        }
        let t = self.line_text(line);
        ls + prev_grapheme(&t, b - ls)
    }

    /// Next grapheme boundary; at a line end, the start of the next line.
    pub(crate) fn next_grapheme(&self, b: usize) -> usize {
        let b = self.floor(b);
        let line = self.line_of(b);
        let (ls, le) = (self.line_start(line), self.line_end(line));
        if b >= le {
            return self.line_next(line);
        }
        let t = self.line_text(line);
        ls + next_grapheme(&t, b - ls)
    }

    pub(crate) fn prev_word(&self, b: usize) -> usize {
        let b = self.floor(b);
        let line = self.line_of(b);
        let ls = self.line_start(line);
        if b == ls {
            return self.prev_grapheme(b);
        }
        let t = self.line_text(line);
        ls + prev_word(&t, b - ls)
    }

    pub(crate) fn next_word(&self, b: usize) -> usize {
        let b = self.floor(b);
        let line = self.line_of(b);
        let (ls, le) = (self.line_start(line), self.line_end(line));
        if b >= le {
            return self.next_grapheme(b);
        }
        let t = self.line_text(line);
        ls + next_word(&t, b - ls)
    }

    /// The word around `b` (double click); `None` on blanks and symbols.
    pub(crate) fn word_at(&self, b: usize) -> Option<Range<usize>> {
        let b = self.floor(b);
        let line = self.line_of(b);
        let ls = self.line_start(line);
        let t = self.line_text(line);
        let rel = (b - ls).min(t.len());
        let around = |rel: usize| {
            let end = next_word(&t, rel);
            let start = prev_word(&t, end);
            (start <= rel && rel <= end && start < end).then(|| ls + start..ls + end)
        };
        // A click on the right half of a word's last letter lands after it.
        around(rel).or_else(|| (rel > 0).then(|| around(prev_grapheme(&t, rel))).flatten())
    }

    /// The full lines covering `r`, including the terminator of the last.
    pub(crate) fn lines_covering(&self, r: Range<usize>) -> Range<usize> {
        let first = self.line_of(r.start);
        // A selection ending at a line start does not include that line.
        let end = if r.end > r.start && r.end == self.line_start(self.line_of(r.end)) {
            r.end - 1
        } else {
            r.end
        };
        let last = self.line_of(end).max(first);
        self.line_start(first)..self.line_next(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Buffer {
        Buffer::from_str(s)
    }

    #[test]
    fn lines_exclude_terminators() {
        let t = b("ab\r\ncd\nef\rgh");
        assert_eq!(t.line_count(), 4);
        assert_eq!(t.line_text(0), "ab");
        assert_eq!(t.line_text(1), "cd");
        assert_eq!(t.line_text(2), "ef");
        assert_eq!(t.line_text(3), "gh");
        assert_eq!(t.line_range(0), 0..2);
        assert_eq!(t.line_start(1), 4);
        assert_eq!(t.line_next(3), t.len());
    }

    #[test]
    fn trailing_terminator_opens_an_empty_line() {
        let t = b("a\n");
        assert_eq!(t.line_count(), 2);
        assert_eq!(t.line_range(1), 2..2);
        assert_eq!(t.line_of(2), 1);
        assert_eq!(b("").line_count(), 1);
    }

    #[test]
    fn offsets_map_to_line_and_char_columns() {
        let t = b("héllo\nwörld\n\nx");
        // `é` and `ö` are two bytes: byte columns differ from char columns.
        assert_eq!(t.line_col(0), (0, 0));
        assert_eq!(t.line_col(3), (0, 2));
        assert_eq!(t.line_col(t.line_start(1) + 3), (1, 2));
        assert_eq!(t.line_col(t.line_start(2)), (2, 0));
        assert_eq!(t.line_col(t.len()), (3, 1));
        for line in 0..t.line_count() {
            for col in 0..=t.line_text(line).chars().count() {
                let at = t.byte_at(line, col);
                assert_eq!(t.line_col(at), (line, col));
            }
        }
    }

    #[test]
    fn byte_at_clamps_to_the_line_and_boundaries() {
        let t = b("ab\ncd");
        assert_eq!(t.byte_at(0, 99), 2);
        assert_eq!(t.byte_at(99, 1), 4);
        let u = b("é");
        assert_eq!(u.floor(1), 0);
        assert_eq!(u.floor(99), 2);
    }

    #[test]
    fn replace_spans_lines_and_keeps_the_rest() {
        let mut t = b("one\ntwo\nthree");
        t.replace(2..9, "X\nY");
        assert_eq!(t.rope().to_string(), "onX\nYhree");
        assert_eq!(t.line_count(), 2);
        t.replace(0..0, "\n");
        assert_eq!(t.line_count(), 3);
        assert_eq!(t.slice(0..99), "\nonX\nYhree");
    }

    #[test]
    fn graphemes_and_words_cross_lines() {
        let t = b("ab\r\ncd");
        assert_eq!(t.next_grapheme(2), 4, "CRLF is one step");
        assert_eq!(t.prev_grapheme(4), 2);
        assert_eq!(t.next_grapheme(5), 6);
        assert_eq!(t.prev_grapheme(0), 0);
        let w = b("foo bar\nbaz");
        assert_eq!(w.next_word(0), 3);
        assert_eq!(w.next_word(3), 7);
        assert_eq!(w.prev_word(7), 4);
        assert_eq!(
            w.prev_word(8),
            7,
            "a line start steps to the previous line end"
        );
        assert_eq!(w.word_at(5), Some(4..7));
        assert_eq!(w.word_at(3), Some(0..3));
    }

    #[test]
    fn indent_and_covering_lines() {
        let t = b("  \tx\ny\nz");
        assert_eq!(t.indent_range(0), 0..3);
        assert_eq!(t.indent_range(1), 5..5);
        assert_eq!(t.lines_covering(1..6), 0..7);
        // A selection ending exactly at a line start leaves that line out.
        assert_eq!(t.lines_covering(0..5), 0..5);
        assert_eq!(t.lines_covering(5..5), 5..7);
    }
}
