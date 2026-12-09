//! Editing: following the shared text, and the commands that change it
//! (typing, auto-close, newline with indentation, indent/unindent,
//! deletion). Everything here works on offsets; nothing needs a layout.

use std::ops::Range;
use std::rc::Rc;

use super::doc::{EditRec, map_pos};
use super::{Reveal, TextArea};
use crate::edit::EditKind;

/// Pairs completed while typing: opener, closer.
const PAIRS: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`')
}

/// Normalize line breaks of inserted text to LF.
fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

impl TextArea {
    // ── following the shared text ───────────────────────────────────────

    /// Catch up with edits made through any view of the text: positions,
    /// shaped lines, scroll and highlight checks follow them.
    pub(crate) fn sync(&mut self) {
        let doc = Rc::clone(&self.doc);
        let d = doc.borrow();
        let v = d.core.version();
        if v == self.seen {
            return;
        }
        match d.core.since(self.seen) {
            Some(edits) => {
                for e in edits {
                    self.follow(e);
                }
            }
            None => {
                self.cache.clear();
                self.recheck_from = None;
            }
        }
        self.seen = v;
        let b = &d.core.buf;
        self.caret = b.floor(self.caret);
        self.anchor = b.floor(self.anchor);
        self.top = self.top.min(b.line_count() - 1);
    }

    fn follow(&mut self, e: &EditRec) {
        self.caret = e.map(self.caret);
        self.anchor = e.map(self.anchor);
        self.primary = None;
        let (l0, l1) = (e.first_line, e.first_line + e.removed_lines);
        let delta = e.inserted_lines as isize - e.removed_lines as isize;
        if e.removed != 0 || e.inserted != 0 {
            let old = std::mem::take(&mut self.cache);
            for (l, line) in old {
                if l < l0 {
                    self.cache.insert(l, line);
                } else if l > l1 {
                    self.cache.insert(l.saturating_add_signed(delta), line);
                }
            }
            if l1 < self.top {
                self.top = self.top.saturating_add_signed(delta);
            } else if l0 < self.top {
                self.top = l0;
                self.top_sub = 0.0;
            }
        }
        self.recheck_from = Some(self.recheck_from.map_or(l0, |f| f.min(l0)));
    }

    /// Replace `r` by `s` as one recorded change of `kind`. `after` is the
    /// `(caret, anchor)` to leave; `None` keeps them where the text moved
    /// them.
    pub(crate) fn change(
        &mut self,
        r: Range<usize>,
        s: &str,
        kind: EditKind,
        after: Option<(usize, usize)>,
    ) {
        self.sync();
        let before = (self.caret, self.anchor);
        let at = |p: usize| map_pos(p, r.start, r.end - r.start, s.len());
        let after = after.unwrap_or((at(before.0), at(before.1)));
        self.doc.borrow_mut().apply(r, s, kind, before, after);
        self.sync();
        let d = self.doc.borrow();
        self.caret = d.core.buf.floor(after.0);
        self.anchor = d.core.buf.floor(after.1);
        drop(d);
        self.goal_x = None;
        self.reveal = Some(Reveal::Caret);
    }

    pub(crate) fn seal(&mut self) {
        self.doc.borrow_mut().history.seal();
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    fn char_before_caret(&self) -> Option<char> {
        self.doc.borrow().core.buf.char_before(self.caret)
    }

    fn char_at_caret(&self) -> Option<char> {
        self.doc.borrow().core.buf.char_at(self.caret)
    }

    /// One level of indentation.
    pub(crate) fn indent_unit(&self) -> String {
        if self.opts.insert_spaces {
            " ".repeat(usize::from(self.opts.tab_width))
        } else {
            "\t".to_string()
        }
    }

    // ── typing ──────────────────────────────────────────────────────────

    /// Type `s` over the selection. A single bracket or quote may complete
    /// itself, step over its closer or wrap the selection.
    pub(crate) fn type_text(&mut self, s: &str) -> bool {
        if self.opts.read_only || s.is_empty() {
            return false;
        }
        let s = normalize(s);
        let mut chars = s.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && self.opts.auto_close
            && let Some(done) = self.complete_pair(c)
        {
            return done;
        }
        let r = self.selection();
        let kind = if r.is_empty() {
            EditKind::Typing
        } else {
            EditKind::Other
        };
        let end = r.start + s.len();
        self.change(r, &s, kind, Some((end, end)));
        true
    }

    /// Bracket and quote handling for typed `c`; `None` = not special.
    fn complete_pair(&mut self, c: char) -> Option<bool> {
        let r = self.selection();
        let closes = PAIRS.iter().any(|(_, close)| *close == c);
        if r.is_empty() && closes && self.char_at_caret() == Some(c) {
            // Typing the closer that is already there steps over it.
            self.caret += c.len_utf8();
            self.anchor = self.caret;
            self.seal();
            return Some(false);
        }
        let (_, close) = *PAIRS.iter().find(|(open, _)| *open == c)?;
        if !r.is_empty() {
            let inner = self.selected_text();
            let wrapped = format!("{c}{inner}{close}");
            let (a, b) = (r.start + c.len_utf8(), r.start + c.len_utf8() + inner.len());
            self.change(r, &wrapped, EditKind::Other, Some((b, a)));
            return Some(true);
        }
        let next_ok = self
            .char_at_caret()
            .is_none_or(|n| n.is_whitespace() || ")]};,>".contains(n));
        let prev = self.char_before_caret();
        let quote_ok =
            !is_quote(c) || prev.is_none_or(|p| !(p.is_alphanumeric() || p == '\\' || p == c));
        if !(next_ok && quote_ok) {
            return None;
        }
        let at = self.caret + c.len_utf8();
        self.change(
            self.caret..self.caret,
            &format!("{c}{close}"),
            EditKind::Typing,
            Some((at, at)),
        );
        Some(true)
    }

    /// Insert pasted, dropped or IME-committed text as its own step.
    pub(crate) fn insert_text(&mut self, s: &str) -> bool {
        if self.opts.read_only || s.is_empty() {
            return false;
        }
        let s = normalize(s);
        let r = self.selection();
        let end = r.start + s.len();
        self.change(r, &s, EditKind::Other, Some((end, end)));
        true
    }

    /// Enter: break the line, keeping its indentation; one level deeper
    /// after an opening bracket (and the closer on its own line).
    pub(crate) fn newline(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        let r = self.selection();
        let mut ins = String::from("\n");
        let mut caret = r.start + 1;
        if self.opts.auto_indent {
            let (indent, opener) = {
                let d = self.doc.borrow();
                let b = &d.core.buf;
                let line = b.line_of(r.start);
                let ind = b.indent_range(line);
                let upto = ind.end.min(r.start);
                let opener = b.char_before(r.start).filter(|c| "{[(".contains(*c));
                (b.slice(ind.start..upto), opener)
            };
            ins.push_str(&indent);
            caret += indent.len();
            if let Some(o) = opener {
                let unit = self.indent_unit();
                ins.push_str(&unit);
                caret += unit.len();
                let closer = PAIRS.iter().find(|(a, _)| *a == o).map(|(_, c)| *c);
                if closer.is_some() && self.char_at_caret_after(&r) == closer {
                    ins.push('\n');
                    ins.push_str(&indent);
                }
            }
        }
        self.change(r, &ins, EditKind::Other, Some((caret, caret)));
        true
    }

    fn char_at_caret_after(&self, r: &Range<usize>) -> Option<char> {
        self.doc.borrow().core.buf.char_at(r.end)
    }

    /// Backspace: the selection, else the pair around the caret, else
    /// spaces back to the previous tab stop in leading indentation, else
    /// one grapheme (or word).
    pub(crate) fn backspace(&mut self, word: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let r = self.selection();
        if !r.is_empty() {
            self.change(r.clone(), "", EditKind::Other, Some((r.start, r.start)));
            return true;
        }
        let c = self.caret;
        if c == 0 {
            return false;
        }
        if self.opts.auto_close
            && let (Some(a), Some(b)) = (self.char_before_caret(), self.char_at_caret())
            && PAIRS.contains(&(a, b))
        {
            let r = c - a.len_utf8()..c + b.len_utf8();
            self.change(r.clone(), "", EditKind::Erase, Some((r.start, r.start)));
            return true;
        }
        let start = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let line = b.line_of(c);
            let ls = b.line_start(line);
            let lead = b.indent_range(line);
            let soft = self.opts.insert_spaces
                && !word
                && c > ls
                && c <= lead.end
                && b.slice(ls..c).chars().all(|x| x == ' ');
            if soft {
                let tw = usize::from(self.opts.tab_width);
                let cols = c - ls;
                let back = if cols.is_multiple_of(tw) {
                    tw
                } else {
                    cols % tw
                };
                c - back
            } else if word {
                b.prev_word(c)
            } else {
                b.prev_grapheme(c)
            }
        };
        self.change(start..c, "", EditKind::Erase, Some((start, start)));
        true
    }

    /// Delete: the selection, else the next grapheme (or word).
    pub(crate) fn delete(&mut self, word: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let r = self.selection();
        if !r.is_empty() {
            self.change(r.clone(), "", EditKind::Other, Some((r.start, r.start)));
            return true;
        }
        let c = self.caret;
        let end = {
            let d = self.doc.borrow();
            if word {
                d.core.buf.next_word(c)
            } else {
                d.core.buf.next_grapheme(c)
            }
        };
        if end <= c {
            return false;
        }
        self.change(c..end, "", EditKind::Erase, Some((c, c)));
        true
    }

    /// Delete `before` bytes before and `after` after the caret (IME).
    pub(crate) fn delete_around(&mut self, before: usize, after: usize) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (a, b) = {
            let d = self.doc.borrow();
            (
                d.core.buf.floor(self.caret.saturating_sub(before)),
                d.core.buf.floor(self.caret + after),
            )
        };
        if a == b {
            return false;
        }
        self.change(a..b, "", EditKind::Other, Some((a, a)));
        true
    }

    /// Cut: the selected text, removed; `None` if nothing is selected.
    pub(crate) fn cut(&mut self) -> Option<String> {
        if self.opts.read_only || !self.has_selection() {
            return None;
        }
        let t = self.selected_text();
        let r = self.selection();
        self.change(r.clone(), "", EditKind::Other, Some((r.start, r.start)));
        Some(t)
    }

    // ── indentation ─────────────────────────────────────────────────────

    /// Tab: indent the selected lines; with no selection insert to the next
    /// tab stop (or a tab). Shift+Tab unindents the lines the caret or
    /// selection touches.
    pub(crate) fn tab(&mut self, shift: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let r = self.selection();
        let multi = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            b.line_of(r.start) != b.line_of(r.end)
        };
        if shift || multi {
            return self.shift_lines(shift);
        }
        if !self.opts.insert_spaces {
            return self.type_text("\t");
        }
        let col = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let ls = b.line_start(b.line_of(r.start));
            let tw = usize::from(self.opts.tab_width);
            let mut col = 0;
            for ch in b.slice(ls..r.start).chars() {
                col += if ch == '\t' { tw - col % tw } else { 1 };
            }
            col
        };
        let tw = usize::from(self.opts.tab_width);
        let pad = " ".repeat(tw - col % tw);
        let end = r.start + pad.len();
        let kind = if r.is_empty() {
            EditKind::Typing
        } else {
            EditKind::Other
        };
        self.change(r, &pad, kind, Some((end, end)));
        true
    }

    /// Indent or unindent every line the selection touches, as one step.
    fn shift_lines(&mut self, outdent: bool) -> bool {
        let (first, last) = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let cover = b.lines_covering(self.selection());
            (
                b.line_of(cover.start),
                b.line_of(cover.end.saturating_sub(1).max(cover.start)),
            )
        };
        let unit = self.indent_unit();
        let tw = usize::from(self.opts.tab_width);
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            for line in first..=last {
                let ls = b.line_start(line);
                if outdent {
                    let ind = b.indent_range(line);
                    let text = b.slice(ind.clone());
                    let cut = if text.starts_with('\t') {
                        1
                    } else {
                        text.chars().take(tw).take_while(|c| *c == ' ').count()
                    };
                    if cut > 0 {
                        edits.push((ls..ls + cut, String::new()));
                    }
                } else if b.line_end(line) > ls || first == last {
                    edits.push((ls..ls, unit.clone()));
                }
            }
        }
        if edits.is_empty() {
            return false;
        }
        self.group(|a| {
            // Bottom up keeps the offsets of the lines above valid.
            for (r, s) in edits.into_iter().rev() {
                a.change(r, &s, EditKind::Other, None);
            }
        });
        true
    }
}
