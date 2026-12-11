use std::ops::Range;
use std::rc::Rc;

use rot_text::Align;
use rot_theme::Rgba;

use super::TextArea;
use super::html::{self, HTML_MIME, RICH_MIME, RichDocument};
use super::ops::Edit;
use super::rich::{CharStyle, ListKind, Para, Rich, RichText, Run, SizeStep, Slice};
use super::sel::Sel;
use crate::ClipData;
use crate::edit::EditKind;

#[derive(Clone, Debug, PartialEq)]
pub enum Format {
    Bold,
    Italic,
    Underline,
    Strike,
    Color(Option<Rgba>),
    Highlight(Option<Rgba>),
    Family(Option<String>),
    Size(SizeStep),
    Link(Option<String>),
    Align(Align),
    List(ListKind),
    ToggleCheck,
    Clear,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormatState {
    pub style: CharStyle,
    pub para: Para,
}

pub const PASTE_MIMES: [&str; 7] = [
    RICH_MIME,
    HTML_MIME,
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

type CharOp = Box<dyn Fn(&mut CharStyle)>;

type ParaOp = Box<dyn Fn(&mut Para)>;

fn char_op(f: &Format, cur: &CharStyle) -> Option<CharOp> {
    Some(match f.clone() {
        Format::Bold => {
            let on = !cur.bold;
            Box::new(move |c| c.bold = on)
        }
        Format::Italic => {
            let on = !cur.italic;
            Box::new(move |c| c.italic = on)
        }
        Format::Underline => {
            let on = !cur.underline;
            Box::new(move |c| c.underline = on)
        }
        Format::Strike => {
            let on = !cur.strike;
            Box::new(move |c| c.strike = on)
        }
        Format::Color(v) => Box::new(move |c| c.color = v),
        Format::Highlight(v) => Box::new(move |c| c.highlight = v),
        Format::Family(v) => {
            let v: Option<Rc<str>> = v.map(Rc::from);
            Box::new(move |c| c.family.clone_from(&v))
        }
        Format::Size(v) => Box::new(move |c| c.size = v),
        Format::Link(v) => {
            let v: Option<Rc<str>> = v.filter(|l| !l.is_empty()).map(Rc::from);
            Box::new(move |c| c.link.clone_from(&v))
        }
        Format::Clear => Box::new(|c| *c = CharStyle::default()),
        Format::Align(_) | Format::List(_) | Format::ToggleCheck => return None,
    })
}

fn para_op(f: &Format, cur: &Para) -> Option<ParaOp> {
    Some(match *f {
        Format::Align(a) => Box::new(move |p| p.align = a),
        Format::List(l) => {
            let l = if l != ListKind::None && cur.list.same_list(l) {
                ListKind::None
            } else {
                l
            };
            Box::new(move |p| p.list = l)
        }
        Format::ToggleCheck => Box::new(|p| {
            if let ListKind::Check { done } = p.list {
                p.list = ListKind::Check { done: !done };
            }
        }),
        _ => return None,
    })
}

impl TextArea {
    pub fn rich(self, on: bool) -> TextArea {
        {
            let mut d = self.doc.borrow_mut();
            let lines = d.core.buf.line_count();
            d.core.rich = on.then(|| Rich::new(lines));
            d.core.touch(0);
        }
        self
    }

    pub fn is_rich(&self) -> bool {
        self.doc.borrow().core.rich.is_some()
    }

    pub fn rich_text(&self) -> RichText {
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let text = b.rope().to_string();
        match &d.core.rich {
            Some(r) => split_at_newlines(r.extract(0..b.len(), 0..b.line_count(), text)),
            None => RichText::plain(&text),
        }
    }

    pub fn set_rich_text(&mut self, t: &RichText) -> bool {
        if *t == self.rich_text() && !self.is_modified() {
            return false;
        }
        self.doc.borrow_mut().reset_rich(t);
        self.sync();
        self.sels.set_one(Sel::at(0));
        self.top = 0;
        self.top_sub = 0.0;
        self.scroll_x = 0.0;
        self.max_w_seen = 0.0;
        self.preedit = None;
        self.typing = None;
        self.cache.clear();
        self.recheck_from = None;
        true
    }

    fn line_start(&self, p: usize) -> bool {
        let d = self.doc.borrow();
        p == 0 || d.core.buf.char_before(p) == Some('\n')
    }

    pub fn format_state(&self) -> FormatState {
        let p = self.sels.primary();
        if let Some((at, s)) = &self.typing
            && *at == p.caret
            && p.is_empty()
        {
            return FormatState {
                style: s.clone(),
                para: self.para_at(p.caret),
            };
        }
        let r = p.range();
        let probe = if r.is_empty() { r.start } else { r.start + 1 };
        let ls = self.line_start(probe) && r.is_empty();
        let d = self.doc.borrow();
        let style = d
            .core
            .rich
            .as_ref()
            .map(|rich| rich.style_at(probe, ls))
            .unwrap_or_default();
        drop(d);
        FormatState {
            style,
            para: self.para_at(r.start),
        }
    }

    fn para_at(&self, p: usize) -> Para {
        let d = self.doc.borrow();
        let line = d.core.buf.line_of(p);
        d.core
            .rich
            .as_ref()
            .map(|r| r.para(line))
            .unwrap_or_default()
    }

    pub fn link_at(&self, p: usize) -> Option<String> {
        let d = self.doc.borrow();
        let s = d.core.rich.as_ref()?.style_at(p + 1, false);
        s.link.map(|l| l.to_string())
    }

    pub(crate) fn typed_style(&self, len: usize) -> Option<Slice> {
        let (at, s) = self.typing.as_ref()?;
        let p = self.sels.primary();
        (*at == p.caret && len > 0).then(|| Slice {
            runs: vec![Run {
                range: 0..len,
                style: s.clone(),
            }],
            paras: Vec::new(),
        })
    }

    pub(crate) fn ends_list(&self) -> bool {
        let p = self.sels.primary();
        if self.sels.len() != 1 || !p.is_empty() {
            return false;
        }
        let d = self.doc.borrow();
        let b = &d.core.buf;
        let line = b.line_of(p.caret);
        let empty = b.line_start(line) == b.line_end(line);
        empty
            && d.core
                .rich
                .as_ref()
                .is_some_and(|r| r.para(line).list != ListKind::None)
    }

    pub fn format(&mut self, f: Format) -> bool {
        if self.opts.read_only || !self.is_rich() {
            return false;
        }
        self.sync();
        let state = self.format_state();
        if let Some(op) = char_op(&f, &state.style) {
            if !self.has_selection() {
                let mut s = state.style;
                op(&mut s);
                self.typing = Some((self.sels.primary().caret, s));
                return true;
            }
            let doc = Rc::clone(&self.doc);
            return self.each(EditKind::Other, |b, sel, _| {
                let r = sel.range();
                if r.is_empty() {
                    return Edit::keep(sel);
                }
                let mut slice = doc.borrow().core.rich_slice(r.clone()).unwrap_or_default();
                slice.restyle(r.len(), &*op);
                keep_text(b.slice(r.clone()), r, sel).with_style(Some(slice))
            });
        }
        let Some(op) = para_op(&f, &state.para) else {
            return false;
        };
        let edits = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let mut blocks: Vec<(usize, usize)> = Vec::new();
            for s in self.sels.iter() {
                let r = s.range();
                let (first, last) = (b.line_of(r.start), b.line_of(r.end));
                match blocks.last_mut() {
                    Some(l) if first <= l.1 + 1 => l.1 = l.1.max(last),
                    _ => blocks.push((first, last)),
                }
            }
            blocks
                .into_iter()
                .map(|(first, last)| {
                    let lines = b.line_start(first)..b.line_end(last);
                    let mut slice = d.core.rich_slice(lines.clone()).unwrap_or_default();
                    slice.paras.iter_mut().for_each(&op);
                    Edit::mapped(lines.clone(), &b.slice(lines)).with_style(Some(slice))
                })
                .collect()
        };
        let to = self.sels.iter().copied().collect();
        self.commit_to(edits, EditKind::Other, Some(to))
    }

    pub(crate) fn toggle_check(&mut self, line: usize) -> bool {
        let (r, text, slice) = {
            let d = self.doc.borrow();
            let b = &d.core.buf;
            let r = b.line_range(line);
            let Some(mut slice) = d.core.rich_slice(r.clone()) else {
                return false;
            };
            let Some(p) = slice.paras.first_mut() else {
                return false;
            };
            let ListKind::Check { done } = p.list else {
                return false;
            };
            p.list = ListKind::Check { done: !done };
            (r.clone(), b.slice(r), slice)
        };
        let to = self.sels.iter().copied().collect();
        self.commit_to(
            vec![Edit::mapped(r, &text).with_style(Some(slice))],
            EditKind::Other,
            Some(to),
        )
    }

    pub(crate) fn selection_rich(&self) -> Option<RichText> {
        let d = self.doc.borrow();
        let rich = d.core.rich.as_ref()?;
        let b = &d.core.buf;
        let mut out: Option<RichText> = None;
        for s in self.sels.iter().filter(|s| !s.is_empty()) {
            let r = s.range();
            let lines = b.line_of(r.start)..b.line_of(r.end) + 1;
            let t = split_at_newlines(rich.extract(r.clone(), lines, b.slice(r)));
            match &mut out {
                Some(o) => o.push_line(t),
                None => out = Some(t),
            }
        }
        out
    }

    pub fn clip_data(&self) -> Option<ClipData> {
        let text = self.copy_text();
        if text.is_empty() {
            return None;
        }
        let mut data = ClipData::text(text);
        if let Some(t) = self.selection_rich() {
            let doc = html::to_html(&RichDocument {
                body: t,
                ..RichDocument::default()
            });
            let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(doc.into_bytes());
            data = data
                .with_bytes(RICH_MIME, bytes.clone())
                .with_bytes(HTML_MIME, bytes);
        }
        Some(data)
    }

    pub(crate) fn paste_rich(&mut self, data: &[u8]) -> Option<bool> {
        let doc = html::from_html(std::str::from_utf8(data).ok()?).ok()?;
        Some(self.paste_styled(doc.body))
    }

    pub(crate) fn paste_html(&mut self, data: &[u8]) -> bool {
        self.paste_styled(html::import_html(&String::from_utf8_lossy(data)))
    }

    fn paste_styled(&mut self, t: RichText) -> bool {
        if self.opts.read_only || t.text.is_empty() || !self.is_rich() {
            return self.insert_text(&t.text);
        }
        let n = t.text.len();
        let doc = Rc::clone(&self.doc);
        self.each(EditKind::Other, |b, sel, _| {
            let r = sel.range();
            let line = b.line_of(r.start);
            let own = doc
                .borrow()
                .core
                .rich
                .as_ref()
                .map(|x| x.para(line))
                .unwrap_or_default();
            let mut paras = t.paras.clone();
            if b.line_start(line) != b.line_end(line)
                && let Some(p) = paras.first_mut()
            {
                *p = own;
            }
            let slice = Slice {
                runs: t
                    .runs
                    .iter()
                    .map(|(range, style)| Run {
                        range: range.clone(),
                        style: style.clone(),
                    })
                    .collect(),
                paras,
            };
            Edit::caret(r, t.text.clone(), n).with_style(Some(slice))
        })
    }
}

fn keep_text(text: String, r: Range<usize>, sel: &Sel) -> Edit {
    Edit::to(r.clone(), text, sel.anchor - r.start, sel.caret - r.start)
}

fn split_at_newlines(mut t: RichText) -> RichText {
    let mut runs = Vec::with_capacity(t.runs.len());
    for (r, s) in t.runs.drain(..) {
        let mut a = r.start;
        let piece = t.text.get(r.clone()).unwrap_or_default();
        for (i, _) in piece.match_indices('\n') {
            let nl = r.start + i;
            if nl > a {
                runs.push((a..nl, s.clone()));
            }
            a = nl + 1;
        }
        if r.end > a {
            runs.push((a..r.end, s));
        }
    }
    t.runs = runs;
    t
}
