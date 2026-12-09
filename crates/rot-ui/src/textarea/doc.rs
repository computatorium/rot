//! The shared part of a text area: text, history, highlighter and the log of
//! recent edits. Views ([`super::TextArea`], several after `share_buffer`)
//! hold it in an `Rc<RefCell<_>>` and learn about each other's edits from
//! the log (positions, cached lines, highlighting).

use std::collections::VecDeque;
use std::ops::Range;

use ropey::Rope;

use super::buffer::Buffer;
use crate::edit::{Change, EditKind, History, Replace};
use crate::theme::SynRole;

/// Syntax highlighting for a [`super::TextArea`]. The area asks for the
/// spans of the lines it shows, once per change of those lines; the
/// implementation keeps whatever parse state it needs between lines and
/// drops it in [`Highlighter::edited`].
pub trait Highlighter {
    /// The text changed at `first_line` (a line index before the change):
    /// forget state from there on. Lines above are unchanged.
    fn edited(&mut self, first_line: usize);

    /// Styled ranges of `line` (byte offsets inside the line's content,
    /// ascending, not overlapping); bytes outside any range are plain.
    fn spans(&mut self, rope: &Rope, line: usize) -> Vec<(Range<usize>, SynRole)>;
}

/// One edit as views need to know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EditRec {
    pub(crate) at: usize,
    pub(crate) removed: usize,
    pub(crate) inserted: usize,
    /// Line of `at` (the same before and after the edit).
    pub(crate) first_line: usize,
    /// Line breaks the edit removed and inserted.
    pub(crate) removed_lines: usize,
    pub(crate) inserted_lines: usize,
}

impl EditRec {
    /// Where byte `p` of the old text is after the edit.
    pub(crate) fn map(&self, p: usize) -> usize {
        map_pos(p, self.at, self.removed, self.inserted)
    }
}

/// Where byte `p` is after `removed` bytes at `at` became `inserted` bytes.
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

/// Text, highlighter and the edit log.
pub(crate) struct Core {
    pub(crate) buf: Buffer,
    pub(crate) hl: Option<Box<dyn Highlighter>>,
    log: VecDeque<EditRec>,
    /// Version of the oldest log entry; the current version is
    /// `base + log.len()`.
    base: u64,
}

impl Core {
    pub(crate) fn version(&self) -> u64 {
        self.base + self.log.len() as u64
    }

    /// The edits since version `seen`; `None` when the log no longer goes
    /// back that far (the view must resynchronize completely).
    pub(crate) fn since(&self, seen: u64) -> Option<impl Iterator<Item = &EditRec>> {
        let skip = usize::try_from(seen.checked_sub(self.base)?).ok()?;
        (skip <= self.log.len()).then(|| self.log.iter().skip(skip))
    }

    /// Tell views that highlighting from `first_line` on may have changed.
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

    /// Replace `r` by `s` as one recorded change of `kind`.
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

    /// Replace everything; the history starts over.
    pub(crate) fn reset(&mut self, text: &str) {
        let len = self.core.buf.len();
        self.core.replace(0..len, text);
        self.history.clear();
    }

    /// Undo or redo one step; the selection to show afterwards.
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

/// The history replaying on the text; keeps the selection it restores.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(d: &mut Doc, at: usize, s: &str) {
        d.apply(
            at..at,
            s,
            EditKind::Typing,
            (at, at),
            (at + s.len(), at + s.len()),
        );
    }

    #[test]
    fn typing_groups_words_and_undo_restores_the_caret() {
        let mut d = Doc::new("");
        for (i, c) in "hello world".char_indices() {
            typed(&mut d, i, &c.to_string());
        }
        assert_eq!(d.core.buf.slice(0..99), "hello world");
        assert_eq!(d.replay(true, (11, 11)), Some((6, 6)));
        assert_eq!(d.core.buf.slice(0..99), "hello ");
        assert_eq!(d.replay(true, (6, 6)), Some((0, 0)));
        assert_eq!(d.core.buf.slice(0..99), "");
        assert_eq!(d.replay(true, (0, 0)), None);
        assert_eq!(d.replay(false, (0, 0)), Some((6, 6)));
        assert_eq!(d.core.buf.slice(0..99), "hello ");
    }

    #[test]
    fn a_group_is_one_step_and_redo_replays_it_whole() {
        let mut d = Doc::new("a a a");
        d.history.begin_group();
        for at in [4, 2, 0] {
            d.apply(at..at + 1, "b", EditKind::Other, (0, 0), (0, 0));
        }
        d.history.end_group();
        assert_eq!(d.core.buf.slice(0..99), "b b b");
        assert!(d.replay(true, (0, 0)).is_some());
        assert_eq!(d.core.buf.slice(0..99), "a a a");
        assert!(d.replay(true, (0, 0)).is_none(), "one step undid all three");
        assert!(d.replay(false, (0, 0)).is_some());
        assert_eq!(d.core.buf.slice(0..99), "b b b");
    }

    #[test]
    fn typing_after_a_group_starts_a_new_step() {
        let mut d = Doc::new("");
        d.history.begin_group();
        typed(&mut d, 0, "a");
        d.history.end_group();
        typed(&mut d, 1, "b");
        assert!(d.replay(true, (2, 2)).is_some());
        assert_eq!(d.core.buf.slice(0..99), "a");
    }

    #[test]
    fn erase_steps_join_in_one_direction() {
        let mut d = Doc::new("abcd");
        for at in [3, 2, 1] {
            d.apply(at..at + 1, "", EditKind::Erase, (at + 1, at + 1), (at, at));
        }
        assert_eq!(d.core.buf.slice(0..99), "a");
        assert_eq!(d.replay(true, (1, 1)), Some((4, 4)));
        assert_eq!(d.core.buf.slice(0..99), "abcd");
    }

    #[test]
    fn saved_state_follows_undo_and_redo() {
        let mut d = Doc::new("x");
        assert!(d.history.is_saved());
        d.apply(1..1, "a", EditKind::Other, (1, 1), (2, 2));
        assert!(!d.history.is_saved());
        d.history.mark_saved();
        assert!(d.history.is_saved());
        d.apply(2..2, "b", EditKind::Other, (2, 2), (3, 3));
        assert!(!d.history.is_saved());
        d.replay(true, (3, 3));
        assert!(d.history.is_saved());
        d.replay(true, (2, 2));
        assert!(!d.history.is_saved());
        // New work after undoing past the saved state cannot return to it.
        d.apply(1..1, "c", EditKind::Other, (1, 1), (2, 2));
        d.replay(true, (2, 2));
        d.replay(false, (1, 1));
        assert!(!d.history.is_saved());
    }

    #[test]
    fn the_log_maps_positions_and_reports_lost_history() {
        let mut d = Doc::new("one\ntwo");
        let v = d.core.version();
        d.apply(3..3, "\nmore", EditKind::Other, (0, 0), (0, 0));
        let r: Vec<_> = d
            .core
            .since(v)
            .map(|i| i.copied().collect())
            .unwrap_or_default();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].first_line, 0);
        assert_eq!((r[0].removed_lines, r[0].inserted_lines), (0, 1));
        assert_eq!(r[0].map(2), 2);
        assert_eq!(r[0].map(5), 10);
        for _ in 0..LOG_LIMIT + 2 {
            d.apply(0..0, "x", EditKind::Other, (0, 0), (0, 0));
        }
        assert!(d.core.since(v).is_none());
        assert!(d.core.since(d.core.version()).is_some());
    }
}
