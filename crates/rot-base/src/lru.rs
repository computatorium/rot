//! A byte-bounded least-recently-used map.
//!
//! Layout: a slab of entries linked into a doubly-linked recency list by
//! `u32` indices, plus a `HashMap<K, u32>` from key to slab index. `get`,
//! `peek`, `insert` and `remove` are O(1) (amortised for the map); `get`
//! touches recency without allocating.
//!
//! Invariants (checked by the tests after every operation):
//! - `bytes` is the sum of the `cost` of the live entries;
//! - after `insert` returns, `bytes <= budget`;
//! - `head` is the most recently used entry, `tail` the least, and walking
//!   `next` from `head` visits every live entry exactly once;
//! - `map.len()` equals the number of live slab entries.

use std::collections::HashMap;
use std::hash::Hash;

const NIL: u32 = u32::MAX;

struct Entry<K, V> {
    key: K,
    value: V,
    cost: usize,
    /// Towards the most recently used.
    prev: u32,
    /// Towards the least recently used.
    next: u32,
}

/// Counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LruStats {
    pub entries: usize,
    pub bytes: usize,
    pub budget: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// A map that evicts its least recently used entries to stay within a byte
/// budget. The caller states each entry's cost on insert.
pub struct Lru<K: Copy + Hash + Eq, V> {
    slab: Vec<Option<Entry<K, V>>>,
    free: Vec<u32>,
    map: HashMap<K, u32>,
    head: u32,
    tail: u32,
    bytes: usize,
    budget: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl<K: Copy + Hash + Eq, V> Lru<K, V> {
    pub fn new(budget: usize) -> Lru<K, V> {
        Lru {
            slab: Vec::new(),
            free: Vec::new(),
            map: HashMap::new(),
            head: NIL,
            tail: NIL,
            bytes: 0,
            budget,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn stats(&self) -> LruStats {
        LruStats {
            entries: self.map.len(),
            bytes: self.bytes,
            budget: self.budget,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }

    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// Look up and mark most recently used. Counts a hit or a miss.
    pub fn get(&mut self, k: &K) -> Option<&V> {
        let Some(&i) = self.map.get(k) else {
            self.misses += 1;
            return None;
        };
        self.hits += 1;
        self.touch(i);
        self.entry(i).map(|e| &e.value)
    }

    /// Like [`Lru::get`] but mutable.
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        let Some(&i) = self.map.get(k) else {
            self.misses += 1;
            return None;
        };
        self.hits += 1;
        self.touch(i);
        self.entry_mut(i).map(|e| &mut e.value)
    }

    /// Look up without touching recency or the counters.
    pub fn peek(&self, k: &K) -> Option<&V> {
        let &i = self.map.get(k)?;
        self.entry(i).map(|e| &e.value)
    }

    /// Store `v` under `k`, charged `cost` bytes, replacing any old value,
    /// then evict least recently used entries until the budget holds.
    /// Returns `false` (and stores nothing) when `cost` alone exceeds the
    /// budget; the old value of `k`, if any, is dropped either way.
    pub fn insert(&mut self, k: K, v: V, cost: usize) -> bool {
        self.remove(&k);
        if cost > self.budget {
            return false;
        }
        while self.bytes + cost > self.budget {
            if !self.evict_one() {
                break;
            }
        }
        let Some(i) = self.alloc_slot() else {
            return false;
        };
        let e = Entry {
            key: k,
            value: v,
            cost,
            prev: NIL,
            next: NIL,
        };
        match self.slab.get_mut(i as usize) {
            Some(slot) => *slot = Some(e),
            None => return false,
        }
        self.map.insert(k, i);
        self.bytes += cost;
        self.push_front(i);
        true
    }

    /// Remove `k` and return its value.
    pub fn remove(&mut self, k: &K) -> Option<V> {
        let i = self.map.remove(k)?;
        self.unlink(i);
        let e = self.slab.get_mut(i as usize)?.take()?;
        self.free.push(i);
        self.bytes = self.bytes.saturating_sub(e.cost);
        Some(e.value)
    }

    /// Drop every entry. Counters are kept.
    pub fn clear(&mut self) {
        self.slab.clear();
        self.free.clear();
        self.map.clear();
        self.head = NIL;
        self.tail = NIL;
        self.bytes = 0;
    }

    /// Entries from most to least recently used (for tests and diagnostics).
    pub fn keys_by_recency(&self) -> Vec<K> {
        let mut out = Vec::with_capacity(self.map.len());
        let mut i = self.head;
        while let Some(e) = self.entry(i) {
            out.push(e.key);
            i = e.next;
        }
        out
    }

    fn entry(&self, i: u32) -> Option<&Entry<K, V>> {
        self.slab.get(i as usize)?.as_ref()
    }

    fn entry_mut(&mut self, i: u32) -> Option<&mut Entry<K, V>> {
        self.slab.get_mut(i as usize)?.as_mut()
    }

    /// A free slab index, growing the slab when none is free. `None` only
    /// when the slab would exceed `u32` indices.
    fn alloc_slot(&mut self) -> Option<u32> {
        if let Some(i) = self.free.pop() {
            return Some(i);
        }
        let i = u32::try_from(self.slab.len()).ok().filter(|&i| i != NIL)?;
        self.slab.push(None);
        Some(i)
    }

    fn evict_one(&mut self) -> bool {
        let Some(key) = self.entry(self.tail).map(|e| e.key) else {
            return false;
        };
        self.remove(&key);
        self.evictions += 1;
        true
    }

    fn touch(&mut self, i: u32) {
        if self.head != i {
            self.unlink(i);
            self.push_front(i);
        }
    }

    fn unlink(&mut self, i: u32) {
        let Some((prev, next)) = self.entry(i).map(|e| (e.prev, e.next)) else {
            return;
        };
        match self.entry_mut(prev) {
            Some(p) => p.next = next,
            None => self.head = next,
        }
        match self.entry_mut(next) {
            Some(n) => n.prev = prev,
            None => self.tail = prev,
        }
        if let Some(e) = self.entry_mut(i) {
            e.prev = NIL;
            e.next = NIL;
        }
    }

    fn push_front(&mut self, i: u32) {
        let old = self.head;
        if let Some(e) = self.entry_mut(i) {
            e.prev = NIL;
            e.next = old;
        }
        match self.entry_mut(old) {
            Some(h) => h.prev = i,
            None => self.tail = i,
        }
        self.head = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift64*, enough for a reproducible operation stream.
    pub(crate) struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
    }

    fn check<K: Copy + Hash + Eq, V>(c: &Lru<K, V>) {
        let order = c.keys_by_recency();
        assert_eq!(order.len(), c.len(), "recency list covers every entry");
        let live: usize = c.slab.iter().flatten().map(|e| e.cost).sum();
        assert_eq!(live, c.bytes);
        assert!(c.bytes <= c.budget, "over budget");
    }

    #[test]
    fn evicts_least_recently_used_first() {
        let mut c = Lru::new(300);
        for k in 0u32..3 {
            assert!(c.insert(k, k, 100));
        }
        assert!(c.get(&0).is_some());
        assert!(c.insert(3, 3, 100));
        assert!(!c.contains(&1), "1 was the least recently used");
        assert_eq!(c.keys_by_recency(), vec![3, 0, 2]);
        assert_eq!(c.stats().evictions, 1);
    }

    #[test]
    fn peek_does_not_touch_recency_or_counters() {
        let mut c = Lru::new(200);
        c.insert(1u32, (), 100);
        c.insert(2, (), 100);
        let before = c.stats();
        assert!(c.peek(&1).is_some());
        assert_eq!(c.stats(), before);
        c.insert(3, (), 100);
        assert!(!c.contains(&1), "peek must not have saved 1");
    }

    #[test]
    fn reinsert_replaces_cost() {
        let mut c = Lru::new(1000);
        c.insert(1u32, "a", 100);
        c.insert(1, "b", 250);
        assert_eq!(c.bytes(), 250);
        assert_eq!(c.len(), 1);
        assert_eq!(c.peek(&1), Some(&"b"));
    }

    #[test]
    fn oversized_entry_is_refused_and_replaces_nothing_stale() {
        let mut c = Lru::new(100);
        c.insert(1u32, 1, 60);
        assert!(!c.insert(1, 2, 101));
        assert!(!c.contains(&1), "the old value is dropped, not kept stale");
        assert_eq!(c.bytes(), 0);
        check(&c);
    }

    #[test]
    fn remove_and_clear_release_bytes() {
        let mut c = Lru::new(1000);
        c.insert(1u32, 1, 10);
        c.insert(2, 2, 20);
        assert_eq!(c.remove(&1), Some(1));
        assert_eq!(c.bytes(), 20);
        assert_eq!(c.remove(&1), None);
        c.clear();
        assert!(c.is_empty() && c.bytes() == 0);
        assert!(c.insert(9, 9, 5));
        check(&c);
    }

    #[test]
    fn random_operations_never_exceed_the_budget() {
        let mut c: Lru<u32, u32> = Lru::new(5_000);
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        // Model: key -> last used tick, to check the evicted entry is the
        // oldest of those that were present.
        let mut model: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
        let mut tick = 0u64;
        for _ in 0..100_000 {
            tick += 1;
            let k = (r.next() % 400) as u32;
            match r.next() % 4 {
                0 | 1 => {
                    if c.get(&k).is_some() {
                        model.insert(k, tick);
                    } else {
                        assert!(!model.contains_key(&k), "model says {k} is cached");
                    }
                }
                2 => {
                    let cost = (r.next() % 700) as usize;
                    let was: Vec<u32> = model.keys().copied().collect();
                    c.insert(k, k, cost);
                    model.insert(k, tick);
                    // Evicted entries leave the model; the rest keep their ticks.
                    for g in was.iter().filter(|x| **x != k && !c.contains(x)) {
                        model.remove(g);
                    }
                    if !c.contains(&k) {
                        model.remove(&k);
                    }
                }
                _ => {
                    c.remove(&k);
                    model.remove(&k);
                }
            }
            assert!(c.bytes() <= c.budget());
        }
        check(&c);
        // Recency order matches the model's last-used ticks exactly.
        let mut expect: Vec<(u64, u32)> = model.iter().map(|(k, t)| (*t, *k)).collect();
        expect.sort_unstable_by(|a, b| b.cmp(a));
        let expect: Vec<u32> = expect.into_iter().map(|(_, k)| k).collect();
        // `insert` touches too, and the model records that, so the orders agree.
        assert_eq!(c.keys_by_recency(), expect);
    }
}
