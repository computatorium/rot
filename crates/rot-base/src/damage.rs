//! Damage accumulator without a heap.

use crate::units::PxRect;

/// Most rectangles a [`Damage`] holds; adding more merges them into one
/// bounding rectangle (bounded work per frame).
pub const DAMAGE_CAPACITY: usize = 8;

/// A few physical rectangles, merged when they overlap or when there are
/// too many.
///
/// Invariants: `len <= DAMAGE_CAPACITY`; the first `len` rectangles are
/// non-empty and pairwise non-overlapping (touching is allowed). The whole
/// value is `Copy` and no operation allocates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Damage {
    rects: [PxRect; DAMAGE_CAPACITY],
    len: usize,
}

impl Damage {
    /// Add `r`. Empty rectangles are ignored; rectangles it overlaps are
    /// absorbed into it. Past [`DAMAGE_CAPACITY`] everything collapses into
    /// one bounding rectangle.
    pub fn add(&mut self, r: PxRect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;
        // Absorb overlapping rects (growing `r` can overlap more, so rescan).
        let mut i = 0;
        while i < self.len {
            match self.rects.get(i) {
                Some(o) if o.intersects(&r) => {
                    r = r.union(o);
                    self.remove(i);
                    i = 0;
                }
                _ => i += 1,
            }
        }
        if let Some(slot) = self.rects.get_mut(self.len) {
            *slot = r;
            self.len += 1;
        } else {
            // Full: the invariant allows no ninth rectangle.
            let all = self.iter().fold(r, |a, b| a.union(b));
            self.clear();
            if let Some(slot) = self.rects.first_mut() {
                *slot = all;
                self.len = 1;
            }
        }
    }

    /// Remove entry `i` by moving the last one into its place.
    fn remove(&mut self, i: usize) {
        let Some(last) = self.len.checked_sub(1) else {
            return;
        };
        let moved = self.rects.get(last).copied().unwrap_or_default();
        if let Some(slot) = self.rects.get_mut(i) {
            *slot = moved;
        }
        self.len = last;
    }

    /// Add every rectangle of `other`.
    pub fn merge(&mut self, other: &Damage) {
        for r in other.iter() {
            self.add(*r);
        }
    }

    /// Move everything into `dst` (merging with what it holds) and leave
    /// `self` empty.
    pub fn take_into(&mut self, dst: &mut Damage) {
        dst.merge(self);
        self.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// The live rectangles.
    pub fn rects(&self) -> &[PxRect] {
        self.rects.get(..self.len).unwrap_or(&[])
    }

    pub fn iter(&self) -> std::slice::Iter<'_, PxRect> {
        self.rects().iter()
    }

    /// Intersect every rectangle with `area`, dropping those left empty.
    pub fn clip_to(&mut self, area: PxRect) {
        let old = *self;
        self.clear();
        for r in old.iter() {
            // Disjoint inputs stay disjoint after clipping, so `add` only
            // appends.
            self.add(r.intersect(&area));
        }
    }
}

impl<'a> IntoIterator for &'a Damage {
    type Item = &'a PxRect;
    type IntoIter = std::slice::Iter<'a, PxRect>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

