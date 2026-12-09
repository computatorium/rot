//! Bounded per-glyph mask cache.
//!
//! Design: one heap mask per (font, glyph, physical size, horizontal
//! subpixel bucket, render mode, variation/synthesis). Rot composites on
//! the CPU, so an atlas texture buys nothing: a glyph is blitted straight
//! from its own mask into the target pixmap. Entries are charged by their
//! byte size plus a fixed overhead; when the budget is exceeded the least
//! recently used entries are evicted down to 3/4 of the budget in one
//! sweep (amortized O(1) per insert, no per-access list maintenance).

use std::collections::HashMap;

/// Bookkeeping overhead charged per entry (key, header, map slot).
const ENTRY_OVERHEAD: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    pub font: u64,
    pub font_index: u32,
    pub glyph: u32,
    /// Physical size in 1/64 px.
    pub size_64: u32,
    /// Horizontal subpixel offset bucket (0..SUBPIXEL_BUCKETS).
    pub x_bucket: u8,
    /// 0 gray, 1 RGB, 2 BGR.
    pub mode: u8,
    pub hinted: bool,
    /// Hash of variation coordinates and synthesis (0 when none).
    pub variant: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaskKind {
    /// One coverage byte per pixel.
    Alpha,
    /// RGBA per pixel: per-channel coverage (alpha unused).
    Subpixel,
    /// Premultiplied RGBA colour image (emoji).
    Color,
}

#[derive(Debug)]
pub(crate) struct GlyphMask {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub kind: MaskKind,
    pub data: Vec<u8>,
}

impl GlyphMask {
    pub fn empty() -> GlyphMask {
        GlyphMask {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
            kind: MaskKind::Alpha,
            data: Vec::new(),
        }
    }
}

struct Entry {
    mask: GlyphMask,
    last_used: u64,
}

/// Cache counters, for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub budget: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// LRU-by-bytes glyph mask cache.
pub struct GlyphCache {
    map: HashMap<GlyphKey, Entry>,
    bytes: usize,
    budget: usize,
    tick: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

fn cost(m: &GlyphMask) -> usize {
    m.data.capacity() + ENTRY_OVERHEAD
}

impl GlyphCache {
    pub fn new(budget: usize) -> GlyphCache {
        GlyphCache {
            map: HashMap::new(),
            bytes: 0,
            budget,
            tick: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats {
            entries: self.map.len(),
            bytes: self.bytes,
            budget: self.budget,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }

    pub(crate) fn get(&mut self, k: &GlyphKey) -> Option<&GlyphMask> {
        self.tick += 1;
        let t = self.tick;
        match self.map.get_mut(k) {
            Some(e) => {
                self.hits += 1;
                e.last_used = t;
                Some(&e.mask)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// Look up without touching recency or counters.
    pub(crate) fn peek(&self, k: &GlyphKey) -> Option<&GlyphMask> {
        self.map.get(k).map(|e| &e.mask)
    }

    pub(crate) fn insert(&mut self, k: GlyphKey, mut mask: GlyphMask) -> &GlyphMask {
        mask.data.shrink_to_fit();
        self.tick += 1;
        let c = cost(&mask);
        if let Some(old) = self.map.remove(&k) {
            self.bytes -= cost(&old.mask);
        }
        if self.bytes + c > self.budget {
            self.evict((self.budget / 4 * 3).saturating_sub(c));
        }
        self.bytes += c;
        let e = self.map.entry(k).or_insert(Entry {
            mask,
            last_used: self.tick,
        });
        &e.mask
    }

    /// Evict least recently used entries until at most `target` bytes remain.
    fn evict(&mut self, target: usize) {
        let mut order: Vec<(u64, GlyphKey)> =
            self.map.iter().map(|(k, e)| (e.last_used, *k)).collect();
        order.sort_unstable_by_key(|(t, _)| *t);
        for (_, k) in order {
            if self.bytes <= target {
                break;
            }
            if let Some(e) = self.map.remove(&k) {
                self.bytes -= cost(&e.mask);
                self.evictions += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(g: u32) -> GlyphKey {
        GlyphKey {
            font: 1,
            font_index: 0,
            glyph: g,
            size_64: 14 * 64,
            x_bucket: 0,
            mode: 0,
            hinted: true,
            variant: 0,
        }
    }

    fn mask(n: usize) -> GlyphMask {
        GlyphMask {
            data: vec![0; n],
            ..GlyphMask::empty()
        }
    }

    #[test]
    fn stays_within_budget_and_evicts_least_recently_used() {
        let mut c = GlyphCache::new(10_000);
        for g in 0..200 {
            c.insert(key(g), mask(300));
            // Keep glyph 0 hot.
            assert!(c.get(&key(0)).is_some(), "hot glyph evicted at {g}");
            assert!(c.stats().bytes <= 10_000, "over budget: {:?}", c.stats());
        }
        assert!(c.stats().evictions > 0);
        assert!(c.get(&key(1)).is_none(), "cold glyph should be gone");
        assert!(c.get(&key(199)).is_some(), "newest glyph kept");
    }

    #[test]
    fn reinsert_does_not_double_count() {
        let mut c = GlyphCache::new(1 << 20);
        c.insert(key(1), mask(100));
        let b = c.stats().bytes;
        c.insert(key(1), mask(100));
        assert_eq!(c.stats().bytes, b);
        assert_eq!(c.stats().entries, 1);
    }
}
