use std::collections::HashMap;
use std::hash::Hash;

const NIL: u32 = u32::MAX;

struct Entry<K, V> {
    key: K,
    value: V,
    cost: usize,

    prev: u32,

    next: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LruStats {
    pub entries: usize,
    pub bytes: usize,
    pub budget: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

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

    pub fn get(&mut self, k: &K) -> Option<&V> {
        let Some(&i) = self.map.get(k) else {
            self.misses += 1;
            return None;
        };
        self.hits += 1;
        self.touch(i);
        self.entry(i).map(|e| &e.value)
    }

    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        let Some(&i) = self.map.get(k) else {
            self.misses += 1;
            return None;
        };
        self.hits += 1;
        self.touch(i);
        self.entry_mut(i).map(|e| &mut e.value)
    }

    pub fn peek(&self, k: &K) -> Option<&V> {
        let &i = self.map.get(k)?;
        self.entry(i).map(|e| &e.value)
    }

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

    pub fn remove(&mut self, k: &K) -> Option<V> {
        let i = self.map.remove(k)?;
        self.unlink(i);
        let e = self.slab.get_mut(i as usize)?.take()?;
        self.free.push(i);
        self.bytes = self.bytes.saturating_sub(e.cost);
        Some(e.value)
    }

    pub fn clear(&mut self) {
        self.slab.clear();
        self.free.clear();
        self.map.clear();
        self.head = NIL;
        self.tail = NIL;
        self.bytes = 0;
    }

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
