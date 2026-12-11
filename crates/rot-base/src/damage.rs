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
        while let Some((i, o)) = self
            .iter()
            .copied()
            .enumerate()
            .find(|(_, o)| o.intersects(&r))
        {
            r = r.union(&o);
            self.remove(i);
        }
        if let Some(slot) = self.rects.get_mut(self.len) {
            *slot = r;
            self.len += 1;
            return;
        }
        let cheapest = self
            .iter()
            .enumerate()
            .min_by_key(|(_, o)| o.union(&r).area() - o.area())
            .map(|(i, o)| (i, o.union(&r)));
        if let Some((i, merged)) = cheapest {
            self.remove(i);
            self.add(merged);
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
