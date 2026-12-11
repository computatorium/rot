use std::collections::VecDeque;
use std::ops::Range;

use ropey::Rope;

use super::buffer::Buffer;
use super::ops::Edit;
use super::rich::{Rich, RichDelta, RichText, Slice, Splice};
use super::sel::Snapshot;
use crate::edit::{Change, History, Replay};
use crate::theme::SynRole;

pub trait Highlighter {
    fn edited(&mut self, first_line: usize);

    fn spans(&mut self, rope: &Rope, line: usize) -> Vec<(Range<usize>, SynRole)>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    at: usize,
    removed: usize,
    inserted: usize,
}

impl Span {
    fn shift(self) -> isize {
        self.inserted as isize - self.removed as isize
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Spans {
    None,
    One(Span),
    Many(Vec<(Span, isize)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditRec {
    spans: Spans,

    pub(crate) first_line: usize,

    pub(crate) removed_lines: usize,
    pub(crate) inserted_lines: usize,
}

impl EditRec {
    pub(crate) fn is_text(&self) -> bool {
        self.spans != Spans::None
    }

    pub(crate) fn map(&self, p: usize) -> usize {
        match &self.spans {
            Spans::None => p,
            Spans::One(s) => map_pos(p, s.at, s.removed, s.inserted),
            Spans::Many(all) => {
                let i = all.partition_point(|(s, _)| s.at < p);
                match i.checked_sub(1).and_then(|k| all.get(k)) {
                    Some((s, before)) => {
                        map_pos(p, s.at, s.removed, s.inserted).saturating_add_signed(*before)
                    }
                    None => p,
                }
            }
        }
    }
}

pub(crate) fn map_pos(p: usize, at: usize, removed: usize, inserted: usize) -> usize {
    if p <= at {
        p
    } else if p >= at + removed {
        p - removed + inserted
    } else {
        at
    }
}

const LOG_LIMIT: usize = 256;

#[derive(Default)]
struct Batch {
    spans: VecDeque<Span>,
    shift: isize,
    lines: isize,
    churn: usize,
    first: usize,
    last: usize,
}

impl Batch {
    fn add(&mut self, at: usize, removed: usize, inserted: usize, lines: (usize, usize, usize)) {
        let (l0, l1, after) = lines;
        let span = Span {
            at,
            removed,
            inserted,
        };
        let empty = self.spans.is_empty();
        let back_end = self
            .spans
            .back()
            .map(|b| (b.at + b.removed).saturating_add_signed(self.shift));
        let (p0, p1) = match (self.spans.front().copied(), back_end) {
            (Some(f), Some(end)) if at + removed > f.at && at < end => {
                let lo = f.at.min(at);
                let hi = end.max(at + removed);
                let pre_hi = hi.saturating_add_signed(-self.shift);
                self.spans.clear();
                self.spans.push_back(Span {
                    at: lo,
                    removed: pre_hi - lo,
                    inserted: (hi - lo + inserted).saturating_sub(removed),
                });
                (l0.saturating_sub(self.churn), l1.saturating_add(self.churn))
            }
            (_, Some(end)) if at >= end => {
                self.spans.push_back(Span {
                    at: at.saturating_add_signed(-self.shift),
                    ..span
                });
                (
                    l0.saturating_add_signed(-self.lines),
                    l1.saturating_add_signed(-self.lines),
                )
            }
            _ => {
                self.spans.push_front(span);
                (l0, l1)
            }
        };
        if empty {
            self.first = p0;
            self.last = p1;
        } else {
            self.first = self.first.min(p0);
            self.last = self.last.max(p1);
        }
        let dl = after as isize - l1 as isize;
        self.shift += span.shift();
        self.lines += dl;
        self.churn += dl.unsigned_abs() + (l1 - l0);
    }

    fn take(&mut self) -> Option<EditRec> {
        let spans = match self.spans.len() {
            0 => return None,
            1 => Spans::One(self.spans.pop_front()?),
            _ => {
                let mut before = 0isize;
                Spans::Many(
                    self.spans
                        .drain(..)
                        .map(|s| {
                            let at = before;
                            before += s.shift();
                            (s, at)
                        })
                        .collect(),
                )
            }
        };
        let removed_lines = self.last - self.first;
        let rec = EditRec {
            spans,
            first_line: self.first,
            removed_lines,
            inserted_lines: removed_lines.saturating_add_signed(self.lines),
        };
        self.shift = 0;
        self.lines = 0;
        self.churn = 0;
        Some(rec)
    }
}

pub(crate) struct Core {
    pub(crate) buf: Buffer,
    pub(crate) hl: Option<Box<dyn Highlighter>>,
    pub(crate) rich: Option<Rich>,
    log: VecDeque<EditRec>,
    batch: Batch,

    base: u64,
}

impl Core {
    pub(crate) fn version(&self) -> u64 {
        self.base + self.log.len() as u64
    }

    pub(crate) fn since(&self, seen: u64) -> Option<impl Iterator<Item = &EditRec>> {
        let skip = usize::try_from(seen.checked_sub(self.base)?).ok()?;
        (skip <= self.log.len()).then(|| self.log.iter().skip(skip))
    }

    pub(crate) fn touch(&mut self, first_line: usize) {
        self.flush();
        self.push(EditRec {
            spans: Spans::None,
            first_line,
            removed_lines: 0,
            inserted_lines: 0,
        });
    }

    fn push(&mut self, e: EditRec) {
        self.log.push_back(e);
        if self.log.len() > LOG_LIMIT {
            self.log.pop_front();
            self.base += 1;
        }
    }

    fn flush(&mut self) {
        let Some(rec) = self.batch.take() else { return };
        if let Some(h) = &mut self.hl {
            h.edited(rec.first_line);
        }
        self.push(rec);
    }

    fn replace(&mut self, r: Range<usize>, s: &str) -> (usize, usize, usize) {
        let start = self.buf.floor(r.start);
        let end = self.buf.floor(r.end).max(start);
        let (l0, l1) = (self.buf.line_of(start), self.buf.line_of(end));
        let line_start = start == 0 || self.buf.char_before(start) == Some('\n');
        self.buf.replace(start..end, s);
        let after = self.buf.line_of(start + s.len());
        if let Some(rich) = &mut self.rich {
            rich.splice(&Splice {
                at: start,
                removed: end - start,
                inserted: s.len(),
                first_line: l0,
                removed_lines: l1 - l0,
                inserted_lines: after - l0,
                line_start,
            });
        }
        self.batch.add(start, end - start, s.len(), (l0, l1, after));
        (start, l0, after)
    }

    pub(crate) fn rich_slice(&self, r: Range<usize>) -> Option<Slice> {
        let rich = self.rich.as_ref()?;
        let (l0, l1) = (self.buf.line_of(r.start), self.buf.line_of(r.end));
        Some(rich.slice(r, l0..l1 + 1))
    }

    fn restyle(&mut self, at: usize, len: usize, first_line: usize, s: Option<&Slice>) {
        if let (Some(rich), Some(s)) = (&mut self.rich, s) {
            rich.restore(at, len, first_line, s);
        }
    }
}

pub(crate) struct Doc {
    pub(crate) core: Core,
    pub(crate) history: History<Snapshot>,
}

impl Doc {
    pub(crate) fn new(text: &str) -> Doc {
        Doc {
            core: Core {
                buf: Buffer::from_str(text),
                hl: None,
                rich: None,
                log: VecDeque::new(),
                batch: Batch::default(),
                base: 0,
            },
            history: History::default(),
        }
    }

    pub(crate) fn apply(&mut self, edits: &[Edit]) -> Vec<Change> {
        let mut out = Vec::with_capacity(edits.len());
        for e in edits.iter().rev() {
            let (r, s) = (&e.range, &e.text);
            let start = self.core.buf.floor(r.start);
            let end = self.core.buf.floor(r.end).max(start);
            let styled = e.styled.as_ref().filter(|_| self.core.rich.is_some());
            if start == end && s.is_empty() && styled.is_none() {
                continue;
            }
            let removed = self.core.buf.slice(start..end);
            if removed == *s && styled.is_none() {
                continue;
            }
            let before = self.core.rich_slice(start..end);
            let (at, l0, _) = self.core.replace(start..end, s);
            self.core.restyle(at, s.len(), l0, styled);
            let after = self.core.rich_slice(at..at + s.len());
            if removed == *s && before == after {
                continue;
            }
            let fmt = before
                .zip(after)
                .map(|(before, after)| Box::new(RichDelta { before, after }));
            out.push(Change {
                at: start,
                removed,
                inserted: s.clone(),
                fmt,
            });
        }
        self.core.flush();
        out
    }

    pub(crate) fn reset(&mut self, text: &str) {
        let len = self.core.buf.len();
        self.core.replace(0..len, text);
        self.core.flush();
        if let Some(rich) = &mut self.core.rich {
            *rich = Rich::new(self.core.buf.line_count());
        }
        self.history.clear();
    }

    pub(crate) fn reset_rich(&mut self, t: &RichText) {
        let len = self.core.buf.len();
        self.core.replace(0..len, &t.text);
        self.core.rich = Some(Rich::from_text(t, self.core.buf.line_count()));
        self.core.touch(0);
        self.history.clear();
    }

    pub(crate) fn replay(&mut self, dir: Replay) -> Option<Snapshot> {
        let core = &mut self.core;
        let snap = self.history.replay(dir, |c| {
            let (r, s, slice) = match dir {
                Replay::Undo => (
                    c.undo_range(),
                    &c.removed,
                    c.fmt.as_ref().map(|f| &f.before),
                ),
                Replay::Redo => (
                    c.redo_range(),
                    &c.inserted,
                    c.fmt.as_ref().map(|f| &f.after),
                ),
            };
            let (at, l0, _) = core.replace(r, s);
            core.restyle(at, s.len(), l0, slice);
        });
        core.flush();
        snap
    }
}
