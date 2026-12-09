use rot_base::Lru;

const ENTRY_OVERHEAD: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    pub font: u64,
    pub font_index: u32,
    pub glyph: u32,

    pub size_64: u32,

    pub x_bucket: u8,

    pub mode: u8,
    pub hinted: bool,

    pub variant: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaskKind {
    Alpha,

    Subpixel,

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

pub type CacheStats = rot_base::LruStats;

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

    pub(crate) fn get(&mut self, k: &GlyphKey) -> Option<&GlyphMask> {
        self.lru.get(k)
    }

    pub(crate) fn peek(&self, k: &GlyphKey) -> Option<&GlyphMask> {
        self.lru.peek(k)
    }

    pub(crate) fn insert(&mut self, k: GlyphKey, mut mask: GlyphMask) {
        mask.data.shrink_to_fit();
        let c = cost(&mask);
        self.lru.insert(k, mask, c);
    }
}
