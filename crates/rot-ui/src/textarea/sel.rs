use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sel {
    pub(crate) anchor: usize,
    pub(crate) caret: usize,
    pub(crate) goal_x: Option<f32>,
}

impl Sel {
    pub(crate) fn new(anchor: usize, caret: usize) -> Sel {
        Sel {
            anchor,
            caret,
            goal_x: None,
        }
    }

    pub(crate) fn at(p: usize) -> Sel {
        Sel::new(p, p)
    }

    pub(crate) fn range(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.anchor == self.caret
    }

    fn forward(&self) -> bool {
        self.caret >= self.anchor
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Snapshot {
    One(usize, usize),
    Many(Box<[(usize, usize)]>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sels {
    all: Vec<Sel>,
    main: usize,
}

impl Default for Sels {
    fn default() -> Sels {
        Sels {
            all: vec![Sel::at(0)],
            main: 0,
        }
    }
}

const SHOWN_SPANS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LineSpans {
    One((usize, usize)),
    Many(Box<[(usize, usize)]>),
}

impl LineSpans {
    pub(crate) fn as_slice(&self) -> &[(usize, usize)] {
        match self {
            LineSpans::One(s) => std::slice::from_ref(s),
            LineSpans::Many(v) => v,
        }
    }
}

impl Sels {
    pub(crate) fn primary(&self) -> Sel {
        self.all.get(self.main).copied().unwrap_or(Sel::at(0))
    }

    pub(crate) fn set_primary(&mut self, s: Sel, floor: impl Fn(usize) -> usize) {
        match self.all.get_mut(self.main) {
            Some(p) => *p = s,
            None => self.set_one(s),
        }
        self.normalise(floor);
    }

    pub(crate) fn len(&self) -> usize {
        self.all.len()
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Sel> {
        self.all.iter()
    }

    pub(crate) fn map(&mut self, f: impl Fn(usize) -> usize, floor: impl Fn(usize) -> usize) {
        for s in &mut self.all {
            s.anchor = f(s.anchor);
            s.caret = f(s.caret);
        }
        self.normalise(floor);
    }

    pub(crate) fn clear_goals(&mut self) {
        for s in &mut self.all {
            s.goal_x = None;
        }
    }

    pub(crate) fn main_index(&self) -> usize {
        self.main
    }

    pub(crate) fn set_one(&mut self, s: Sel) {
        self.all.clear();
        self.all.push(s);
        self.main = 0;
    }

    pub(crate) fn set_all(&mut self, all: Vec<Sel>, main: usize, floor: impl Fn(usize) -> usize) {
        if all.is_empty() {
            return;
        }
        self.main = main.min(all.len() - 1);
        self.all = all;
        self.normalise(floor);
    }

    pub(crate) fn add(&mut self, s: Sel, floor: impl Fn(usize) -> usize) {
        self.all.push(s);
        self.main = self.all.len() - 1;
        self.normalise(floor);
    }

    pub(crate) fn remove_at(&mut self, p: usize) -> bool {
        if self.all.len() < 2 {
            return false;
        }
        let Some(i) = self
            .all
            .iter()
            .position(|s| s.range().contains(&p) || s.caret == p)
        else {
            return false;
        };
        self.all.remove(i);
        if self.main >= i && self.main > 0 {
            self.main -= 1;
        }
        true
    }

    pub(crate) fn collapse(&mut self) -> bool {
        if self.all.len() < 2 {
            return false;
        }
        let p = self.primary();
        self.set_one(p);
        true
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let p = self.primary();
        if self.all.len() < 2 {
            return Snapshot::One(p.anchor, p.caret);
        }
        let mut v = Vec::with_capacity(self.all.len());
        v.push((p.anchor, p.caret));
        v.extend(
            self.all
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != self.main)
                .map(|(_, s)| (s.anchor, s.caret)),
        );
        Snapshot::Many(v.into_boxed_slice())
    }

    pub(crate) fn same_as(&self, snap: &Snapshot) -> bool {
        match snap {
            Snapshot::One(a, c) => {
                self.all.len() == 1 && self.primary().anchor == *a && self.primary().caret == *c
            }
            Snapshot::Many(_) => self.snapshot() == *snap,
        }
    }

    pub(crate) fn restore(&mut self, snap: &Snapshot, floor: impl Fn(usize) -> usize) {
        self.all.clear();
        match snap {
            Snapshot::One(a, c) => self.all.push(Sel::new(*a, *c)),
            Snapshot::Many(v) => self.all.extend(v.iter().map(|&(a, c)| Sel::new(a, c))),
        }
        self.main = 0;
        self.normalise(floor);
    }

    pub(crate) fn touching(&self, lo: usize, hi: usize) -> impl Iterator<Item = &Sel> {
        let first = self.all.partition_point(|s| s.range().end < lo);
        self.all
            .get(first..)
            .unwrap_or_default()
            .iter()
            .take_while(move |s| s.range().start <= hi)
    }

    pub(crate) fn line_spans(&self, line_of: impl Fn(usize) -> usize) -> LineSpans {
        let span = |s: &Sel| {
            let (a, b) = (line_of(s.anchor), line_of(s.caret));
            (a.min(b), a.max(b))
        };
        match self.all.as_slice() {
            [one] => LineSpans::One(span(one)),
            all if all.len() > SHOWN_SPANS => {
                let lo = all.first().map_or(0, |s| span(s).0);
                let hi = all.last().map_or(0, |s| span(s).1);
                LineSpans::One((lo, hi))
            }
            all => LineSpans::Many(all.iter().map(span).collect()),
        }
    }

    fn normalise(&mut self, floor: impl Fn(usize) -> usize) {
        for s in &mut self.all {
            s.anchor = floor(s.anchor);
            s.caret = floor(s.caret);
        }
        if self.all.len() < 2 {
            self.main = 0;
            if self.all.is_empty() {
                self.all.push(Sel::at(0));
            }
            return;
        }
        let main = self.primary();
        self.all.sort_by_key(|s| {
            let r = s.range();
            (r.start, r.end)
        });
        let mut out: Vec<Sel> = Vec::with_capacity(self.all.len());
        let mut at = 0;
        for s in self.all.drain(..) {
            let is_main = s == main;
            match out.last_mut() {
                Some(p) if overlaps(&p.range(), &s.range()) => {
                    let (a, b) = (p.range(), s.range());
                    let (lo, hi) = (a.start.min(b.start), a.end.max(b.end));
                    let forward = if is_main { s.forward() } else { p.forward() };
                    *p = if forward {
                        Sel::new(lo, hi)
                    } else {
                        Sel::new(hi, lo)
                    };
                    if is_main {
                        at = out.len() - 1;
                    }
                }
                _ => {
                    if is_main {
                        at = out.len();
                    }
                    out.push(s);
                }
            }
        }
        self.all = out;
        self.main = at;
    }
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    b.start < a.end || (b.start == a.end && (a.is_empty() || b.is_empty()))
}
