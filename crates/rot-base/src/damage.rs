use crate::units::PxRect;

pub const DAMAGE_CAPACITY: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Damage {
    rects: [PxRect; DAMAGE_CAPACITY],
    len: usize,
}

impl Damage {
    pub fn add(&mut self, r: PxRect) {
        if r.is_empty() {
            return;
        }
        let mut r = r;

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
            let all = self.iter().fold(r, |a, b| a.union(b));
            self.clear();
            if let Some(slot) = self.rects.first_mut() {
                *slot = all;
                self.len = 1;
            }
        }
    }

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

    pub fn merge(&mut self, other: &Damage) {
        for r in other.iter() {
            self.add(*r);
        }
    }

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

    pub fn rects(&self) -> &[PxRect] {
        self.rects.get(..self.len).unwrap_or(&[])
    }

    pub fn iter(&self) -> std::slice::Iter<'_, PxRect> {
        self.rects().iter()
    }

    pub fn clip_to(&mut self, area: PxRect) {
        let old = *self;
        self.clear();
        for r in old.iter() {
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
