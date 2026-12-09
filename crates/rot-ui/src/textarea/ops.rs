use std::ops::Range;
use std::rc::Rc;

use super::complete::CompleteList;
use super::doc::{EditRec, map_pos};
use super::{Reveal, TextArea};
use crate::edit::EditKind;
use crate::popup::PopupSpec;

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

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

impl TextArea {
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

    pub(crate) fn indent_unit(&self) -> String {
        if self.opts.insert_spaces {
            " ".repeat(usize::from(self.opts.tab_width))
        } else {
            "\t".to_string()
        }
    }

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

    fn complete_pair(&mut self, c: char) -> Option<bool> {
        let r = self.selection();
        let closes = PAIRS.iter().any(|(_, close)| *close == c);
        if r.is_empty() && closes && self.char_at_caret() == Some(c) {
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

    pub(crate) fn cut(&mut self) -> Option<String> {
        if self.opts.read_only || !self.has_selection() {
            return None;
        }
        let t = self.selected_text();
        let r = self.selection();
        self.change(r.clone(), "", EditKind::Other, Some((r.start, r.start)));
        Some(t)
    }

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

    pub fn indent(&mut self) -> bool {
        self.shift_lines(false)
    }

    pub fn outdent(&mut self) -> bool {
        self.shift_lines(true)
    }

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
            for (r, s) in edits.into_iter().rev() {
                a.change(r, &s, EditKind::Other, None);
            }
        });
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Upper,
    Lower,
    Title,
    Swap,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SortOpts {
    pub reverse: bool,
    pub unique: bool,
    pub ignore_case: bool,
}

const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
const BRACKET_SCAN: usize = 200_000;
const COMPLETE_MAX: usize = 200;

fn convert_case(s: &str, case: Case) -> String {
    match case {
        Case::Upper => s.to_uppercase(),
        Case::Lower => s.to_lowercase(),
        Case::Swap => s
            .chars()
            .flat_map(|c| {
                if c.is_uppercase() {
                    c.to_lowercase().collect::<Vec<_>>()
                } else {
                    c.to_uppercase().collect::<Vec<_>>()
                }
            })
            .collect(),
        Case::Title => {
            let mut out = String::with_capacity(s.len());
            let mut start = true;
            for c in s.chars() {
                if c.is_alphanumeric() {
                    if start {
                        out.extend(c.to_uppercase());
                    } else {
                        out.extend(c.to_lowercase());
                    }
                    start = false;
                } else {
                    out.push(c);
                    start = c != '\'';
                }
            }
            out
        }
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn leading_ws(s: &str) -> &str {
    let n = s.len() - s.trim_start_matches([' ', '\t']).len();
    s.get(..n).unwrap_or("")
}

impl TextArea {
    fn line_span(&self) -> (usize, usize) {
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let cover = b.lines_covering(self.selection());
        (
            b.line_of(cover.start),
            b.line_of(cover.end.saturating_sub(1).max(cover.start)),
        )
    }

    fn line_block(&self, first: usize, last: usize) -> (Range<usize>, String) {
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let r = b.line_start(first)..b.line_next(last);
        let t = b.slice(r.clone());
        (r, t)
    }

    fn rewrite_lines(
        &mut self,
        first: usize,
        last: usize,
        mut f: impl FnMut(&str) -> String,
    ) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (r, text) = self.line_block(first, last);
        let mut out = String::with_capacity(text.len() + 16);
        let mut marks: Vec<(usize, usize, usize, usize)> = Vec::new();
        let mut old_at = r.start;
        for seg in text.split_inclusive('\n') {
            let body = seg.strip_suffix('\n').unwrap_or(seg);
            let new = f(body);
            marks.push((old_at, body.len(), out.len(), new.len()));
            out.push_str(&new);
            if seg.len() > body.len() {
                out.push('\n');
            }
            old_at += seg.len();
        }
        if out == text {
            return false;
        }
        let total = out.len();
        let map = |p: usize| -> usize {
            if p >= r.end {
                return r.start + total + (p - r.end);
            }
            let i = marks.partition_point(|m| m.0 <= p).saturating_sub(1);
            match marks.get(i) {
                Some(&(old, old_len, new, new_len)) => {
                    let col = (p - old) as isize + new_len as isize - old_len as isize;
                    r.start + new + col.clamp(0, new_len as isize) as usize
                }
                None => p,
            }
        };
        let after = (map(self.caret), map(self.anchor));
        self.change(r, &out, EditKind::Other, Some(after));
        true
    }

    pub fn duplicate_lines(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (first, last) = self.line_span();
        let (r, text) = self.line_block(first, last);
        let (ins, shift) = if text.ends_with('\n') {
            (text.clone(), text.len())
        } else {
            (format!("\n{text}"), text.len() + 1)
        };
        let after = (self.caret + shift, self.anchor + shift);
        self.change(r.end..r.end, &ins, EditKind::Other, Some(after));
        true
    }

    pub fn move_lines(&mut self, down: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (first, last) = self.line_span();
        let n = self.line_count();
        if (down && last + 1 >= n) || (!down && first == 0) {
            return false;
        }
        let (lo, hi, other_line) = if down {
            (first, last + 1, last + 1)
        } else {
            (first - 1, last, first - 1)
        };
        let (r, region) = self.line_block(lo, hi);
        let (_, own_text) = self.line_block(first, last);
        let (_, other_text) = self.line_block(other_line, other_line);
        let own = own_text.strip_suffix('\n').unwrap_or(&own_text);
        let other = other_text.strip_suffix('\n').unwrap_or(&other_text);
        let mut out = if down {
            format!("{other}\n{own}")
        } else {
            format!("{own}\n{other}")
        };
        if region.ends_with('\n') {
            out.push('\n');
        }
        let k = other.len() + 1;
        let shift = |p: usize| if down { p + k } else { p.saturating_sub(k) };
        let after = (shift(self.caret), shift(self.anchor));
        self.change(r, &out, EditKind::Other, Some(after));
        true
    }

    pub fn delete_lines(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (first, last) = self.line_span();
        let (mut r, text) = self.line_block(first, last);
        if r.is_empty() {
            return false;
        }
        if !text.ends_with('\n') && r.start > 0 {
            r.start -= 1;
        }
        let at = r.start;
        self.change(r, "", EditKind::Other, Some((at, at)));
        true
    }

    pub fn insert_line(&mut self, above: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (at, indent) = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let sel = self.selection();
            let line = b.line_of(if above { sel.start } else { sel.end });
            let ind = if self.opts.auto_indent {
                b.slice(b.indent_range(line))
            } else {
                String::new()
            };
            let at = if above {
                b.line_start(line)
            } else {
                b.line_end(line)
            };
            (at, ind)
        };
        let (ins, caret) = if above {
            (format!("{indent}\n"), at + indent.len())
        } else {
            (format!("\n{indent}"), at + 1 + indent.len())
        };
        self.change(at..at, &ins, EditKind::Other, Some((caret, caret)));
        true
    }

    pub fn join_lines(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (first, mut last) = self.line_span();
        if first == last {
            last += 1;
        }
        if last >= self.line_count() {
            return false;
        }
        let (r, caret, joined) = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let mut out = b.line_text(first).trim_end().to_string();
            let mut caret = None;
            for l in first + 1..=last {
                let t = b.line_text(l);
                let t = t.trim();
                if t.is_empty() {
                    continue;
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                if caret.is_none() {
                    caret = Some(out.len());
                }
                out.push_str(t);
            }
            let start = b.line_start(first);
            (
                start..b.line_end(last),
                start + caret.unwrap_or(out.len()).saturating_sub(1),
                out,
            )
        };
        self.change(r, &joined, EditKind::Other, Some((caret, caret)));
        true
    }

    pub fn toggle_comment(&mut self, token: &str) -> bool {
        if self.opts.read_only || token.is_empty() {
            return false;
        }
        let (first, last) = self.line_span();
        let (_, text) = self.line_block(first, last);
        let live: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if live.is_empty() {
            return false;
        }
        let all = live
            .iter()
            .all(|l| l.trim_start_matches([' ', '\t']).starts_with(token));
        if all {
            self.rewrite_lines(first, last, |l| {
                let ind = leading_ws(l);
                match l.get(ind.len()..).and_then(|rest| rest.strip_prefix(token)) {
                    Some(rest) => format!("{ind}{}", rest.strip_prefix(' ').unwrap_or(rest)),
                    None => l.to_string(),
                }
            })
        } else {
            let width = live.iter().map(|l| leading_ws(l).len()).min().unwrap_or(0);
            self.rewrite_lines(first, last, |l| {
                if l.trim().is_empty() {
                    return l.to_string();
                }
                let (head, tail) = l.split_at(width.min(l.len()));
                format!("{head}{token} {tail}")
            })
        }
    }

    pub fn toggle_block_comment(&mut self, open: &str, close: &str) -> bool {
        if self.opts.read_only || open.is_empty() || close.is_empty() {
            return false;
        }
        let r = if self.has_selection() {
            self.selection()
        } else {
            let (first, last) = self.line_span();
            let (r, t) = self.line_block(first, last);
            r.start..r.start + t.trim_end_matches('\n').len()
        };
        let text = self.doc.borrow().core.buf.slice(r.clone());
        let t = text.trim();
        if t.is_empty() {
            return false;
        }
        let wrapped =
            t.len() >= open.len() + close.len() && t.starts_with(open) && t.ends_with(close);
        let out = if wrapped {
            let inner = t
                .get(open.len()..t.len() - close.len())
                .unwrap_or("")
                .trim_matches(' ');
            text.replacen(t, inner, 1)
        } else {
            text.replacen(t, &format!("{open} {t} {close}"), 1)
        };
        let end = r.start + out.len();
        self.change(r.clone(), &out, EditKind::Other, Some((end, r.start)));
        true
    }

    pub fn change_case(&mut self, case: Case) -> bool {
        if self.opts.read_only {
            return false;
        }
        let sel = self.selection();
        let r = if sel.is_empty() {
            let word = self.doc.borrow().core.buf.word_at(self.caret);
            match word {
                Some(w) => w,
                None => return false,
            }
        } else {
            sel.clone()
        };
        let old = self.doc.borrow().core.buf.slice(r.clone());
        let new = convert_case(&old, case);
        if new == old {
            return false;
        }
        let end = r.start + new.len();
        let after = if sel.is_empty() {
            let c = self.caret.min(end);
            (c, c)
        } else if self.caret >= self.anchor {
            (end, r.start)
        } else {
            (r.start, end)
        };
        self.change(r, &new, EditKind::Other, Some(after));
        true
    }

    pub fn sort_lines(&mut self, opts: SortOpts) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (mut first, mut last) = self.line_span();
        if first == last {
            first = 0;
            last = self.line_count() - 1;
        }
        let (r, text) = self.line_block(first, last);
        let nl = text.ends_with('\n');
        let mut lines: Vec<&str> = text
            .strip_suffix('\n')
            .unwrap_or(&text)
            .split('\n')
            .collect();
        let key = |l: &str| {
            if opts.ignore_case {
                l.to_lowercase()
            } else {
                l.to_string()
            }
        };
        lines.sort_by_cached_key(|l| key(l));
        if opts.unique {
            lines.dedup_by(|a, b| key(a) == key(b));
        }
        if opts.reverse {
            lines.reverse();
        }
        let mut out = lines.join("\n");
        if nl {
            out.push('\n');
        }
        if out == text {
            return false;
        }
        let end = r.start + out.len();
        self.change(r.clone(), &out, EditKind::Other, Some((end, r.start)));
        true
    }

    pub fn trim_trailing_whitespace(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        let span = {
            let d = self.doc.borrow();
            let dirty = |l: ropey::RopeSlice<'_>| {
                let mut chars = l
                    .chars()
                    .reversed()
                    .skip_while(|c| matches!(c, '\n' | '\r'));
                matches!(chars.next(), Some(' ' | '\t'))
            };
            let mut it = d
                .core
                .buf
                .rope()
                .lines()
                .enumerate()
                .filter(|(_, l)| dirty(*l))
                .map(|(i, _)| i);
            it.next().map(|f| (f, it.last().unwrap_or(f)))
        };
        match span {
            Some((first, last)) => {
                self.rewrite_lines(first, last, |l| l.trim_end_matches([' ', '\t']).to_string())
            }
            None => false,
        }
    }

    pub fn ensure_final_newline(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        let len = self.len();
        if len == 0 || self.doc.borrow().core.buf.char_before(len) == Some('\n') {
            return false;
        }
        self.change(len..len, "\n", EditKind::Other, None);
        true
    }

    pub fn convert_indent(&mut self, to_spaces: bool) -> bool {
        let tw = usize::from(self.opts.tab_width);
        let last = self.line_count() - 1;
        self.rewrite_lines(0, last, |l| {
            let ind = leading_ws(l);
            let rest = l.get(ind.len()..).unwrap_or("");
            let mut cols = 0;
            for c in ind.chars() {
                cols += if c == '\t' { tw - cols % tw } else { 1 };
            }
            let new = if to_spaces {
                " ".repeat(cols)
            } else {
                format!("{}{}", "\t".repeat(cols / tw), " ".repeat(cols % tw))
            };
            format!("{new}{rest}")
        })
    }

    pub fn select_line(&mut self) -> bool {
        let (first, last) = self.line_span();
        let (r, _) = self.line_block(first, last);
        self.select(r)
    }

    pub fn matching_bracket(&self) -> Option<(usize, usize)> {
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let rope = b.rope();
        let c = rope.byte_to_char(b.floor(self.caret));
        let probe = |at: usize| -> Option<(usize, char)> {
            let ch = (at < rope.len_chars()).then(|| rope.char(at))?;
            BRACKETS
                .iter()
                .any(|(o, cl)| *o == ch || *cl == ch)
                .then_some((at, ch))
        };
        let (at, ch) = probe(c).or_else(|| c.checked_sub(1).and_then(probe))?;
        let found = if let Some((o, cl)) = BRACKETS.iter().find(|(o, _)| *o == ch) {
            let mut depth = 0usize;
            let mut found = None;
            for (i, x) in rope.chars_at(at).enumerate().take(BRACKET_SCAN) {
                if x == *o {
                    depth += 1;
                } else if x == *cl {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        found = Some(at + i);
                        break;
                    }
                }
            }
            found
        } else {
            let (o, cl) = BRACKETS.iter().find(|(_, cl)| *cl == ch)?;
            let mut depth = 0usize;
            let mut found = None;
            for (i, x) in rope
                .chars_at(at + 1)
                .reversed()
                .enumerate()
                .take(BRACKET_SCAN)
            {
                if x == *cl {
                    depth += 1;
                } else if x == *o {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        found = Some(at - i);
                        break;
                    }
                }
            }
            found
        };
        let other = found?;
        Some((rope.char_to_byte(at), rope.char_to_byte(other)))
    }

    pub fn word_prefix(&self) -> Range<usize> {
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let mut start = self.caret;
        while let Some(c) = b.char_before(start)
            && is_word_char(c)
        {
            start -= c.len_utf8();
        }
        start..self.caret
    }

    pub fn complete(&mut self, items: Vec<String>) -> Option<PopupSpec> {
        if self.opts.read_only {
            return None;
        }
        let prefix = self.word_prefix();
        let typed = self.doc.borrow().core.buf.slice(prefix.clone());
        let mut seen = std::collections::HashSet::new();
        let mut shown: Vec<String> = items
            .into_iter()
            .filter(|w| w.len() > typed.len() && w.starts_with(&typed) && seen.insert(w.clone()))
            .collect();
        shown.sort();
        shown.truncate(COMPLETE_MAX);
        if shown.is_empty() {
            return None;
        }
        self.pending = Some((shown.clone(), prefix));
        let r = self.caret_rect;
        let anchor = crate::geom::Bounds::new(r.x, r.y, r.x + r.w, r.y + r.h);
        Some(PopupSpec::below(anchor, Box::new(CompleteList::new(shown))))
    }

    pub(crate) fn complete_chosen(&mut self, index: usize) -> bool {
        let Some((items, prefix)) = self.pending.take() else {
            return false;
        };
        let Some(word) = items.get(index) else {
            return false;
        };
        let end = prefix.start + word.len();
        self.change(
            prefix.start..self.caret,
            word,
            EditKind::Other,
            Some((end, end)),
        );
        true
    }

    pub(crate) fn complete_dismissed(&mut self) {
        self.pending = None;
    }
}
