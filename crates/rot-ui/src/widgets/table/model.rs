use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggled(self) -> SortDir {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }
}

pub fn next_sort(current: Option<(usize, SortDir)>, column: usize) -> (usize, SortDir) {
    match current {
        Some((c, d)) if c == column => (c, d.toggled()),
        _ => (column, SortDir::Asc),
    }
}


#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub(super) keys: HashSet<u64>,
    pub(super) anchor: Option<u64>,
    pub(super) cursor: Option<u64>,
}

impl Selection {
    pub fn new() -> Selection {
        Selection::default()
    }
    pub fn contains(&self, key: u64) -> bool {
        self.keys.contains(&key)
    }
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn keys(&self) -> impl Iterator<Item = u64> + '_ {
        self.keys.iter().copied()
    }
    pub fn anchor(&self) -> Option<u64> {
        self.anchor
    }
    pub fn cursor(&self) -> Option<u64> {
        self.cursor
    }
    pub fn clear(&mut self) -> bool {
        let had = !self.keys.is_empty();
        self.keys.clear();
        had
    }
    pub fn set_single(&mut self, key: u64) -> bool {
        let same = self.keys.len() == 1
            && self.keys.contains(&key)
            && self.anchor == Some(key)
            && self.cursor == Some(key);
        if same {
            return false;
        }
        self.keys.clear();
        self.keys.insert(key);
        self.anchor = Some(key);
        self.cursor = Some(key);
        true
    }
    pub fn toggle(&mut self, key: u64) -> bool {
        if !self.keys.remove(&key) {
            self.keys.insert(key);
        }
        self.anchor = Some(key);
        self.cursor = Some(key);
        true
    }
    pub fn set_cursor(&mut self, key: u64) -> bool {
        self.cursor.replace(key) != Some(key)
    }

    pub fn select_range(
        &mut self,
        key_of: &dyn Fn(usize) -> u64,
        a: usize,
        b: usize,
        additive: bool,
    ) {
        if !additive {
            self.keys.clear();
        }
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.keys.extend((lo..=hi).map(key_of));
        self.cursor = Some(key_of(b));
        if self.anchor.is_none() {
            self.anchor = Some(key_of(a));
        }
    }

    pub fn select_all(&mut self, n: usize, key_of: &dyn Fn(usize) -> u64) {
        self.keys = (0..n).map(key_of).collect();
        if n > 0 {
            self.anchor.get_or_insert_with(|| key_of(0));
            self.cursor.get_or_insert_with(|| key_of(0));
        }
    }

    pub fn retain(&mut self, mut f: impl FnMut(u64) -> bool) {
        self.keys.retain(|k| f(*k));
        if self.anchor.is_some_and(|k| !f(k)) {
            self.anchor = self.cursor;
        }
    }
    pub(crate) fn forget_cursor(&mut self) {
        self.cursor = None;
        self.anchor = None;
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell<'a> {
    pub text: Cow<'a, str>,

    pub tone: Tone,
    pub bold: bool,
    pub marks: Vec<std::ops::Range<usize>>,
}

impl<'a> Cell<'a> {
    pub fn text(t: impl Into<Cow<'a, str>>) -> Cell<'a> {
        Cell {
            text: t.into(),
            ..Cell::default()
        }
    }

    pub fn number(n: impl Display) -> Cell<'static> {
        Cell::text(n.to_string())
    }
    pub fn tone(mut self, t: Tone) -> Cell<'a> {
        self.tone = t;
        self
    }

    pub fn muted(self) -> Cell<'a> {
        self.tone(Tone::Muted)
    }
    pub fn bold(mut self, b: bool) -> Cell<'a> {
        self.bold = b;
        self
    }
    pub fn marks(mut self, marks: Vec<std::ops::Range<usize>>) -> Cell<'a> {
        self.marks = marks;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expand {
    Unchanged,

    Changed,

    NeedsChildren,
}

pub trait TableModel: 'static {
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn key(&self, row: usize) -> u64;
    fn cell(&self, row: usize, column: usize) -> Cell<'_>;

    fn row_of_key(&self, key: u64) -> Option<usize> {
        (0..self.len()).find(|r| self.key(*r) == key)
    }

    fn is_tree(&self) -> bool {
        false
    }
    fn depth(&self, _row: usize) -> usize {
        0
    }

    fn expanded(&self, _row: usize) -> Option<bool> {
        None
    }
    fn set_expanded(&mut self, _row: usize, _expanded: bool) -> Expand {
        Expand::Unchanged
    }
    fn parent_row(&self, _row: usize) -> Option<usize> {
        None
    }

    fn group(&self, _row: usize) -> Option<Cow<'_, str>> {
        None
    }

    fn icon(&self, _row: usize) -> Option<Cow<'_, str>> {
        None
    }

    fn thumbnail(&self, _row: usize) -> Option<crate::Image> {
        None
    }
}
