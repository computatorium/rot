use std::ops::Range;
use std::rc::Rc;

use super::buffer::Buffer;
use super::complete::CompleteList;
use super::doc::EditRec;
use super::rich::Slice;
use super::sel::Sel;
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

fn normalize(s: &str) -> std::borrow::Cow<'_, str> {
    if s.contains('\r') {
        std::borrow::Cow::Owned(s.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

pub(crate) struct Edit {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
    sel: Option<(usize, usize)>,
    pub(crate) styled: Option<Slice>,
}

impl Edit {
    pub(crate) fn mapped(range: Range<usize>, text: &str) -> Edit {
        Edit {
            range,
            text: text.to_string(),
            sel: None,
            styled: None,
        }
    }

    pub(crate) fn to(range: Range<usize>, text: String, anchor: usize, caret: usize) -> Edit {
        Edit {
            range,
            text,
            sel: Some((anchor, caret)),
            styled: None,
        }
    }

    pub(crate) fn caret(range: Range<usize>, text: String, caret: usize) -> Edit {
        Edit::to(range, text, caret, caret)
    }

    pub(crate) fn with_style(mut self, s: Option<Slice>) -> Edit {
        self.styled = s;
        self
    }

    pub(crate) fn keep(s: &Sel) -> Edit {
        let r = s.range();
        Edit::to(
            r.start..r.start,
            String::new(),
            s.anchor - r.start,
            s.caret - r.start,
        )
    }
}

impl TextArea {
    pub(crate) fn sync(&mut self) {
        let doc = Rc::clone(&self.doc);
        let d = doc.borrow();
        let v = d.core.version();
        if v == self.seen {
            return;
        }
        let b = &d.core.buf;
        match d.core.since(self.seen) {
            Some(edits) => {
                for e in edits {
                    self.follow(e, |p| b.floor(p));
                }
            }
            None => {
                self.sels.map(|p| p, |p| b.floor(p));
                self.cache.clear();
                self.recheck_from = None;
            }
        }
        self.seen = v;
        self.top = self.top.min(b.line_count() - 1);
    }

    fn follow(&mut self, e: &EditRec, floor: impl Fn(usize) -> usize) {
        self.sels.map(|p| e.map(p), floor);
        self.x_primary = None;
        let (l0, l1) = (e.first_line, e.first_line + e.removed_lines);
        let delta = e.inserted_lines as isize - e.removed_lines as isize;
        if e.is_text() {
            let old = std::mem::take(&mut self.cache);
            for (l, line) in old {
                if l < l0 {
                    self.cache.insert(l, line);
                } else if l > l1 {
                    let mut line = line;
                    if delta != 0 {
                        line.number = None;
                    }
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
        if self.is_rich() {
            self.cache.retain(|l, _| *l < l0);
        }
        self.recheck_from = Some(self.recheck_from.map_or(l0, |f| f.min(l0)));
    }

    pub(crate) fn commit(&mut self, edits: Vec<Edit>, kind: EditKind) -> bool {
        self.commit_to(edits, kind, None)
    }

    pub(crate) fn commit_to(
        &mut self,
        mut edits: Vec<Edit>,
        kind: EditKind,
        to: Option<Vec<Sel>>,
    ) -> bool {
        self.sync();
        edits.sort_by_key(|e| e.range.start);
        let mut end = 0;
        for e in &mut edits {
            if e.range.start < end {
                e.range.start = end;
                e.range.end = e.range.end.max(end);
            }
            end = e.range.end;
        }
        let before = self.sels.snapshot();
        let changes = self.doc.borrow_mut().apply(&edits);
        self.sync();
        let explicit = to.or_else(|| {
            edits.iter().all(|e| e.sel.is_some()).then(|| {
                let mut shift = 0isize;
                let mut out = Vec::with_capacity(edits.len());
                for e in &edits {
                    let start = e.range.start.saturating_add_signed(shift);
                    if let Some((a, c)) = e.sel {
                        out.push(Sel::new(start + a, start + c));
                    }
                    shift += e.text.len() as isize - e.range.len() as isize;
                }
                out
            })
        });
        let doc = Rc::clone(&self.doc);
        if let Some(all) = explicit {
            let main = self.sels.main_index();
            let d = doc.borrow();
            self.sels.set_all(all, main, |p| d.core.buf.floor(p));
        }
        self.sels.clear_goals();
        let changed = !changes.is_empty();
        let moved = !self.sels.same_as(&before);
        if changed {
            let after = self.sels.snapshot();
            doc.borrow_mut()
                .history
                .record(changes, kind, before, after);
        } else {
            self.seal();
        }
        edits.clear();
        self.scratch = edits;
        self.reveal = Some(Reveal::Caret);
        changed || moved
    }

    pub(crate) fn each(
        &mut self,
        kind: EditKind,
        mut f: impl FnMut(&Buffer, &Sel, bool) -> Edit,
    ) -> bool {
        self.sync();
        let main = self.sels.main_index();
        let mut edits = std::mem::take(&mut self.scratch);
        {
            let d = self.doc.borrow();
            edits.extend(
                self.sels
                    .iter()
                    .enumerate()
                    .map(|(i, s)| f(&d.core.buf, s, i == main)),
            );
        }
        self.commit(edits, kind)
    }

    fn kind_for(&self, empty: EditKind) -> EditKind {
        if self.sels.iter().all(Sel::is_empty) {
            empty
        } else {
            EditKind::Other
        }
    }

    pub(crate) fn seal(&mut self) {
        self.doc.borrow_mut().history.seal();
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.sels.iter().any(|s| !s.is_empty())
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
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) if self.opts.auto_close => Some(c),
            _ => None,
        };
        let kind = self.kind_for(EditKind::Typing);
        let typed = self.typed_style(s.len());
        self.each(kind, |b, sel, _| {
            single
                .and_then(|c| pair_edit(b, sel, c))
                .unwrap_or_else(|| {
                    Edit::caret(sel.range(), s.to_string(), s.len()).with_style(typed.clone())
                })
        })
    }

    pub(crate) fn insert_text(&mut self, s: &str) -> bool {
        if self.opts.read_only || s.is_empty() {
            return false;
        }
        let s = normalize(s);
        let n = self.sels.len();
        let body = s.strip_suffix('\n').unwrap_or(&s);
        let parts: Option<Vec<&str>> = (n > 1)
            .then(|| body.split('\n').collect::<Vec<_>>())
            .filter(|p| p.len() == n);
        let mut i = 0;
        let typed = parts.is_none().then(|| self.typed_style(s.len())).flatten();
        self.each(EditKind::Other, |_, sel, _| {
            let t = parts.as_ref().and_then(|p| p.get(i)).copied().unwrap_or(&s);
            i += 1;
            Edit::caret(sel.range(), t.to_string(), t.len()).with_style(typed.clone())
        })
    }

    pub(crate) fn newline(&mut self) -> bool {
        if self.opts.read_only {
            return false;
        }
        if self.ends_list() {
            return self.format(super::Format::List(super::ListKind::None));
        }
        let auto = self.opts.auto_indent;
        let unit = self.indent_unit();
        self.each(EditKind::Other, |b, sel, _| {
            let r = sel.range();
            let mut ins = String::from("\n");
            if auto {
                let line = b.line_of(r.start);
                let ind = b.indent_range(line);
                let indent = b.slice(ind.start..ind.end.min(r.start));
                ins.push_str(&indent);
                let opener = b.char_before(r.start).filter(|c| "{[(".contains(*c));
                if let Some(o) = opener {
                    ins.push_str(&unit);
                    let caret = ins.len();
                    let closer = PAIRS.iter().find(|(a, _)| *a == o).map(|(_, c)| *c);
                    if closer.is_some() && b.char_at(r.end) == closer {
                        ins.push('\n');
                        ins.push_str(&indent);
                    }
                    return Edit::caret(r, ins, caret);
                }
            }
            let caret = ins.len();
            Edit::caret(r, ins, caret)
        })
    }

    pub(crate) fn backspace(&mut self, word: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let (pairs, spaces, tw) = (
            self.opts.auto_close,
            self.opts.insert_spaces,
            usize::from(self.opts.tab_width),
        );
        let kind = self.kind_for(EditKind::Erase);
        self.each(kind, |b, sel, _| {
            let r = sel.range();
            if !r.is_empty() {
                return Edit::caret(r, String::new(), 0);
            }
            let c = sel.caret;
            if c == 0 {
                return Edit::keep(sel);
            }
            if pairs
                && let (Some(a), Some(z)) = (b.char_before(c), b.char_at(c))
                && PAIRS.contains(&(a, z))
            {
                return Edit::caret(c - a.len_utf8()..c + z.len_utf8(), String::new(), 0);
            }
            let line = b.line_of(c);
            let ls = b.line_start(line);
            let lead = b.indent_range(line);
            let soft = spaces
                && !word
                && c > ls
                && c <= lead.end
                && b.slice(ls..c).chars().all(|x| x == ' ');
            let start = if soft {
                let cols = c - ls;
                c - if cols.is_multiple_of(tw) {
                    tw
                } else {
                    cols % tw
                }
            } else if word {
                b.prev_word(c)
            } else {
                b.prev_grapheme(c)
            };
            Edit::caret(start..c, String::new(), 0)
        })
    }

    pub(crate) fn delete(&mut self, word: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let kind = self.kind_for(EditKind::Erase);
        self.each(kind, |b, sel, _| {
            let r = sel.range();
            if !r.is_empty() {
                return Edit::caret(r, String::new(), 0);
            }
            let c = sel.caret;
            let end = if word {
                b.next_word(c)
            } else {
                b.next_grapheme(c)
            };
            if end <= c {
                return Edit::keep(sel);
            }
            Edit::caret(c..end, String::new(), 0)
        })
    }

    pub(crate) fn delete_around(&mut self, before: usize, after: usize) -> bool {
        if self.opts.read_only {
            return false;
        }
        self.each(EditKind::Other, |b, sel, main| {
            if !main {
                return Edit::keep(sel);
            }
            let a = b.floor(sel.caret.saturating_sub(before));
            let z = b.floor(sel.caret + after);
            Edit::caret(a..z, String::new(), 0)
        })
    }

    pub fn copy_text(&self) -> String {
        let d = self.doc.borrow();
        let mut out = String::new();
        for s in self.sels.iter().filter(|s| !s.is_empty()) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&d.core.buf.slice(s.range()));
        }
        out
    }

    pub fn cut(&mut self) -> Option<String> {
        if self.opts.read_only || !self.has_selection() {
            return None;
        }
        let t = self.copy_text();
        self.each(EditKind::Other, |_, sel, _| {
            Edit::caret(sel.range(), String::new(), 0)
        });
        Some(t)
    }

    pub(crate) fn tab(&mut self, shift: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let multi = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            self.sels.iter().any(|s| {
                let r = s.range();
                b.line_of(r.start) != b.line_of(r.end)
            })
        };
        if shift || multi {
            return self.shift_lines(shift);
        }
        if !self.opts.insert_spaces {
            return self.type_text("\t");
        }
        let tw = usize::from(self.opts.tab_width);
        let kind = self.kind_for(EditKind::Typing);
        self.each(kind, |b, sel, _| {
            let r = sel.range();
            let ls = b.line_start(b.line_of(r.start));
            let mut col = 0;
            for ch in b.slice(ls..r.start).chars() {
                col += if ch == '\t' { tw - col % tw } else { 1 };
            }
            let pad = " ".repeat(tw - col % tw);
            let n = pad.len();
            Edit::caret(r, pad, n)
        })
    }

    pub fn indent(&mut self) -> bool {
        self.shift_lines(false)
    }

    pub fn outdent(&mut self) -> bool {
        self.shift_lines(true)
    }

    fn shift_lines(&mut self, outdent: bool) -> bool {
        if self.opts.read_only {
            return false;
        }
        let unit = self.indent_unit();
        let tw = usize::from(self.opts.tab_width);
        let edits = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let mut lines: Vec<(usize, usize)> = self
                .sels
                .iter()
                .map(|s| {
                    let cover = b.lines_covering(s.range());
                    (
                        b.line_of(cover.start),
                        b.line_of(cover.end.saturating_sub(1).max(cover.start)),
                    )
                })
                .collect();
            lines.dedup();
            let mut edits = Vec::new();
            let mut done = None;
            for (first, last) in lines {
                for line in first..=last {
                    if done.is_some_and(|d| line <= d) {
                        continue;
                    }
                    done = Some(line);
                    let ls = b.line_start(line);
                    if outdent {
                        let text = b.slice(b.indent_range(line));
                        let cut = if text.starts_with('\t') {
                            1
                        } else {
                            text.chars().take(tw).take_while(|c| *c == ' ').count()
                        };
                        if cut > 0 {
                            edits.push(Edit::mapped(ls..ls + cut, ""));
                        }
                    } else if b.line_end(line) > ls || first == last {
                        edits.push(Edit::mapped(ls..ls, &unit));
                    }
                }
            }
            edits
        };
        !edits.is_empty() && self.commit(edits, EditKind::Other)
    }

    pub fn selections(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.sels.iter().map(Sel::range)
    }

    pub fn collapse_selections(&mut self) -> bool {
        let done = self.sels.collapse();
        if done {
            self.seal();
            self.reveal = Some(Reveal::Caret);
        }
        done
    }

    pub fn add_caret_vertical(&mut self, down: bool) -> bool {
        self.sync();
        let p = self.sels.primary();
        let to = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let (line, col) = b.line_col(p.caret);
            let target = if down {
                line + 1
            } else {
                match line.checked_sub(1) {
                    Some(l) => l,
                    None => return false,
                }
            };
            if target >= b.line_count() {
                return false;
            }
            b.byte_at(target, col)
        };
        let doc = Rc::clone(&self.doc);
        let d = doc.borrow();
        self.sels.add(Sel::at(to), |q| d.core.buf.floor(q));
        drop(d);
        self.seal();
        self.reveal = Some(Reveal::Caret);
        true
    }

    fn needle(&mut self) -> Option<String> {
        self.sync();
        let p = self.sels.primary();
        if !p.is_empty() {
            return Some(self.doc.borrow().core.buf.slice(p.range()));
        }
        let doc = Rc::clone(&self.doc);
        let d = doc.borrow();
        let w = d.core.buf.word_at(p.caret)?;
        self.sels
            .set_primary(Sel::new(w.start, w.end), |q| d.core.buf.floor(q));
        None
    }

    pub fn add_next_match(&mut self) -> bool {
        let Some(needle) = self.needle() else {
            self.seal();
            self.reveal = Some(Reveal::Caret);
            return true;
        };
        if needle.is_empty() {
            return false;
        }
        let hay = self.text();
        let after = self.sels.iter().map(|s| s.range().end).max().unwrap_or(0);
        let taken = |at: usize| self.sels.iter().any(|s| s.range().start == at);
        let found = hay
            .get(after..)
            .into_iter()
            .flat_map(|t| {
                t.match_indices(needle.as_str())
                    .map(move |(i, _)| after + i)
            })
            .chain(hay.match_indices(needle.as_str()).map(|(i, _)| i))
            .find(|&at| !taken(at));
        let Some(at) = found else {
            return false;
        };
        let doc = Rc::clone(&self.doc);
        let d = doc.borrow();
        self.sels
            .add(Sel::new(at, at + needle.len()), |p| d.core.buf.floor(p));
        drop(d);
        self.seal();
        self.reveal = Some(Reveal::Caret);
        true
    }

    pub fn select_all_matches(&mut self) -> bool {
        let needle = match self.needle() {
            Some(n) => n,
            None => self.selected_text(),
        };
        if needle.is_empty() {
            return false;
        }
        let hay = self.text();
        let main = self.sels.primary().range().start;
        let all: Vec<Sel> = hay
            .match_indices(needle.as_str())
            .map(|(i, _)| Sel::new(i, i + needle.len()))
            .collect();
        let at = all.iter().position(|s| s.anchor == main).unwrap_or(0);
        let doc = Rc::clone(&self.doc);
        let d = doc.borrow();
        self.sels.set_all(all, at, |p| d.core.buf.floor(p));
        drop(d);
        self.seal();
        self.reveal = Some(Reveal::Caret);
        true
    }
}

fn pair_edit(b: &Buffer, sel: &Sel, c: char) -> Option<Edit> {
    let r = sel.range();
    let closes = PAIRS.iter().any(|(_, close)| *close == c);
    if r.is_empty() && closes && b.char_at(sel.caret) == Some(c) {
        return Some(Edit::caret(
            sel.caret..sel.caret,
            String::new(),
            c.len_utf8(),
        ));
    }
    let (_, close) = *PAIRS.iter().find(|(open, _)| *open == c)?;
    if !r.is_empty() {
        let inner = b.slice(r.clone());
        let (a, z) = (c.len_utf8(), c.len_utf8() + inner.len());
        return Some(Edit::to(r, format!("{c}{inner}{close}"), a, z));
    }
    let next_ok = b
        .char_at(sel.caret)
        .is_none_or(|n| n.is_whitespace() || ")]};,>".contains(n));
    let prev = b.char_before(sel.caret);
    let quote_ok =
        !is_quote(c) || prev.is_none_or(|p| !(p.is_alphanumeric() || p == '\\' || p == c));
    (next_ok && quote_ok)
        .then(|| Edit::caret(sel.caret..sel.caret, format!("{c}{close}"), c.len_utf8()))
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
    fn replace_one(&mut self, r: Range<usize>, s: &str, caret: usize, anchor: usize) -> bool {
        self.commit_to(
            vec![Edit::mapped(r, s)],
            EditKind::Other,
            Some(vec![Sel::new(anchor, caret)]),
        )
    }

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
        let to = self
            .sels
            .iter()
            .map(|s| Sel::new(map(s.anchor), map(s.caret)))
            .collect();
        self.commit_to(vec![Edit::mapped(r, &out)], EditKind::Other, Some(to))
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
        let p = self.sels.primary();
        self.replace_one(r.end..r.end, &ins, p.caret + shift, p.anchor + shift)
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
        let p = self.sels.primary();
        self.replace_one(r, &out, shift(p.caret), shift(p.anchor))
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
        self.replace_one(r, "", at, at)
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
        self.replace_one(at..at, &ins, caret, caret)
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
        self.replace_one(r, &joined, caret, caret)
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
        let r = if !self.sels.primary().is_empty() {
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
        self.replace_one(r.clone(), &out, end, r.start)
    }

    pub fn change_case(&mut self, case: Case) -> bool {
        if self.opts.read_only {
            return false;
        }
        self.each(EditKind::Other, |b, sel, _| {
            let r = if sel.is_empty() {
                match b.word_at(sel.caret) {
                    Some(w) => w,
                    None => return Edit::keep(sel),
                }
            } else {
                sel.range()
            };
            let new = convert_case(&b.slice(r.clone()), case);
            let n = new.len();
            if sel.is_empty() {
                let c = (sel.caret - r.start).min(n);
                Edit::caret(r, new, c)
            } else if sel.caret >= sel.anchor {
                Edit::to(r, new, 0, n)
            } else {
                Edit::to(r, new, n, 0)
            }
        })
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
        self.replace_one(r.clone(), &out, end, r.start)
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
        self.commit(vec![Edit::mapped(len..len, "\n")], EditKind::Other)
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
        let c = rope.byte_to_char(b.floor(self.caret()));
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
        let caret = self.caret();
        let mut start = caret;
        while let Some(c) = b.char_before(start)
            && is_word_char(c)
        {
            start -= c.len_utf8();
        }
        start..caret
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
        let word = word.clone();
        self.each(EditKind::Other, |_, sel, main| {
            if !main {
                return Edit::keep(sel);
            }
            let n = word.len();
            Edit::caret(prefix.start..sel.caret, word.clone(), n)
        })
    }

    pub(crate) fn complete_dismissed(&mut self) {
        self.pending = None;
    }
}
