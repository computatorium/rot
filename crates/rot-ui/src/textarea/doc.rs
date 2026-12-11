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
pub(crate) struct EditRec {
    pub(crate) at: usize,
    pub(crate) removed: usize,
    pub(crate) inserted: usize,

    pub(crate) first_line: usize,

    pub(crate) removed_lines: usize,
    pub(crate) inserted_lines: usize,
}

impl EditRec {
    pub(crate) fn map(&self, p: usize) -> usize {
        map_pos(p, self.at, self.removed, self.inserted)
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

pub(crate) struct Core {
    pub(crate) buf: Buffer,
    pub(crate) hl: Option<Box<dyn Highlighter>>,
    pub(crate) rich: Option<Rich>,
    log: VecDeque<EditRec>,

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
        self.push(EditRec {
            at: 0,
            removed: 0,
            inserted: 0,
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

    pub(crate) fn replace(&mut self, r: Range<usize>, s: &str) -> (usize, usize, usize) {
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
        self.push(EditRec {
            at: start,
            removed: end - start,
            inserted: s.len(),
            first_line: l0,
            removed_lines: l1 - l0,
            inserted_lines: after - l0,
        });
        if let Some(h) = &mut self.hl {
            h.edited(l0);
        }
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
        out
    }

    pub(crate) fn reset(&mut self, text: &str) {
        let len = self.core.buf.len();
        self.core.replace(0..len, text);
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
        self.history.replay(dir, |c| {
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
        })
    }
}
