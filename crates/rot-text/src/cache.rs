//! Bounded per-glyph mask cache.
//!
//! Design: one heap mask per (font, glyph, physical size, horizontal
//! subpixel bucket, render mode, variation/synthesis). Rot composites on
//! the CPU, so an atlas texture buys nothing: a glyph is blitted straight
//! from its own mask into the target pixmap. Entries are charged by their
//! byte size plus a fixed overhead; when the budget is exceeded the least
//! recently used entries are evicted one at a time ([`rot_base::Lru`], O(1)).

use rot_base::Lru;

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

/// Cache counters, for diagnostics and tests.
pub type CacheStats = rot_base::LruStats;

/// Byte-bounded glyph mask cache on [`rot_base::Lru`]. A mask larger than
/// the whole budget is never stored (the caller simply does not draw it).
pub struct GlyphCache {
    lru: Lru<GlyphKey, GlyphMask>,
}

fn cost(m: &GlyphMask) -> usize {
    m.data.capacity() + ENTRY_OVERHEAD
}

impl GlyphCache {
    pub fn new(budget: usize) -> GlyphCache {
        GlyphCache {
            lru: Lru::new(budget),
        }
    }

    pub fn stats(&self) -> CacheStats {
        self.lru.stats()
    }

    pub fn clear(&mut self) {
        self.lru.clear();
    }

    /// Look up and mark most recently used (counts a hit or a miss).
    pub(crate) fn get(&mut self, k: &GlyphKey) -> Option<&GlyphMask> {
        self.lru.get(k)
    }

    /// Look up without touching recency or counters.
    pub(crate) fn peek(&self, k: &GlyphKey) -> Option<&GlyphMask> {
        self.lru.peek(k)
    }

    pub(crate) fn insert(&mut self, k: GlyphKey, mut mask: GlyphMask) {
        mask.data.shrink_to_fit();
        let c = cost(&mask);
        self.lru.insert(k, mask, c);
    }
}

