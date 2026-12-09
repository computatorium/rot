use std::collections::VecDeque;
use std::ops::Range;

use ropey::Rope;

use super::buffer::Buffer;
use crate::edit::{Change, EditKind, History, Replace};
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

    pub(crate) fn replace(&mut self, r: Range<usize>, s: &str) {
        let start = self.buf.floor(r.start);
        let end = self.buf.floor(r.end).max(start);
        let (l0, l1) = (self.buf.line_of(start), self.buf.line_of(end));
        self.buf.replace(start..end, s);
        let after = self.buf.line_of(start + s.len());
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
    }
}

pub(crate) struct Doc {
    pub(crate) core: Core,
    pub(crate) history: History,
}

impl Doc {
    pub(crate) fn new(text: &str) -> Doc {
        Doc {
            core: Core {
                buf: Buffer::from_str(text),
                hl: None,
                log: VecDeque::new(),
                base: 0,
            },
            history: History::default(),
        }
    }

    pub(crate) fn apply(
        &mut self,
        r: Range<usize>,
        s: &str,
        kind: EditKind,
        sel_before: (usize, usize),
        sel_after: (usize, usize),
    ) {
        let start = self.core.buf.floor(r.start);
        let end = self.core.buf.floor(r.end).max(start);
        if start == end && s.is_empty() {
            return;
        }
        let removed = self.core.buf.slice(start..end);
        self.core.replace(start..end, s);
        self.history.record(Change {
            at: start,
            removed,
            inserted: s.to_string(),
            sel_before,
            sel_after,
            kind,
        });
    }

    pub(crate) fn reset(&mut self, text: &str) {
        let len = self.core.buf.len();
        self.core.replace(0..len, text);
        self.history.clear();
    }

    pub(crate) fn replay(&mut self, undo: bool, sel: (usize, usize)) -> Option<(usize, usize)> {
        let mut out = sel;
        let mut rp = Replayer {
            core: &mut self.core,
            sel: &mut out,
        };
        let done = if undo {
            self.history.undo_on(&mut rp)
        } else {
            self.history.redo_on(&mut rp)
        };
        done.then_some(out)
    }
}

struct Replayer<'a> {
    core: &'a mut Core,
    sel: &'a mut (usize, usize),
}

impl Replace for Replayer<'_> {
    fn replace(&mut self, r: Range<usize>, s: &str) {
        self.core.replace(r, s);
    }
    fn set_selection(&mut self, caret: usize, anchor: usize) {
        *self.sel = (caret, anchor);
    }
}
