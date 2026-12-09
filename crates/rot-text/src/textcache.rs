//! The shared shaped-text cache and elision.
//!
//! One bounded [`Lru`] maps `(hash(text), style key, wrap width, scale,
//! font epoch, mode)` to a shared [`TextLayout`]. The text itself is stored
//! next to the layout and compared on every hit, so a 64-bit hash collision
//! is a miss, never a wrong layout. A hit allocates nothing: the key is
//! `Copy`, the text is hashed in place and the result is an `Rc` clone.
//!
//! Invalidation is by epoch (font set or locale changed): the epoch is part
//! of the key, stale entries are never found again and age out of the LRU.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rot_base::{Lru, LruStats};

use crate::shape::{WidthKey, sane_scale};
use crate::{TextLayout, TextStyle, TextSystem};

/// Default budget of the shaped-text cache.
pub const DEFAULT_TEXT_CACHE_BYTES: usize = 2 << 20;

/// Bytes charged per entry before the text, and per text byte: a shaped
/// layout costs roughly this much (runs, clusters, glyphs, line data).
const ENTRY_BASE: usize = 512;
const PER_BYTE: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    /// Shaped and wrapped at the quantised width in `width`.
    Plain,
    /// Elided to the available width, quantised like `Plain`, in `width`.
    Elided(Elide),
}

/// Which part of a line an ellipsis replaces when the line does not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Elide {
    /// Keep the start: `long tit…`.
    End,
    /// Keep both ends: `long…itle`.
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TextKey {
    text: u64,
    style: u64,
    width: u32,
    scale: u32,
    epoch: u32,
    mode: Mode,
}

struct Entry {
    /// The text the layout was made from (the caller's, before cleaning).
    text: Box<str>,
    layout: Rc<TextLayout>,
}

/// The cache proper; owned by [`TextSystem`].
pub(crate) struct TextCache {
    lru: Lru<TextKey, Entry>,
}

fn hash_text(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

impl TextCache {
    pub fn new(budget: usize) -> TextCache {
        TextCache {
            lru: Lru::new(budget),
        }
    }

    pub fn stats(&self) -> LruStats {
        self.lru.stats()
    }

    fn get(&mut self, key: &TextKey, text: &str) -> Option<Rc<TextLayout>> {
        self.lru
            .get(key)
            .filter(|e| &*e.text == text)
            .map(|e| Rc::clone(&e.layout))
    }

    fn insert(&mut self, key: TextKey, text: &str, layout: Rc<TextLayout>) {
        let cost = ENTRY_BASE + PER_BYTE * text.len();
        let entry = Entry {
            text: text.into(),
            layout,
        };
        self.lru.insert(key, entry, cost);
    }
}

impl TextSystem {
    fn text_key(
        &self,
        text: &str,
        style: &TextStyle,
        width: u32,
        scale: f32,
        mode: Mode,
    ) -> TextKey {
        TextKey {
            text: hash_text(text),
            style: style.key(),
            width,
            scale: scale.to_bits(),
            epoch: self.epoch,
            mode,
        }
    }

    /// Shaped-text cache counters (entries, bytes, hits, misses).
    pub fn text_cache_stats(&self) -> LruStats {
        self.texts.stats()
    }

    /// Lay out plain text through the shared cache. `width` (logical px)
    /// wraps, quantised down to 1/64 px; `None` keeps one line per
    /// paragraph. A hit shapes nothing and allocates nothing; equal calls
    /// share one layout.
    pub fn layout_cached(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: Option<f32>,
        scale: f32,
    ) -> Rc<TextLayout> {
        let scale = sane_scale(scale);
        let wk = WidthKey::new(width);
        let key = self.text_key(text, style, wk.bits(), scale, Mode::Plain);
        if let Some(l) = self.texts.get(&key, text) {
            return l;
        }
        let layout = Rc::new(self.build_layout(text, style, &[], wk, scale));
        self.texts.insert(key, text, Rc::clone(&layout));
        layout
    }

    /// Lay out one line of `text` so it fits `avail` logical px, cut at
    /// grapheme boundaries with an ellipsis (`how` says where) when it does
    /// not fit.
    /// Line breaks and tabs become spaces. The result is at most `avail`
    /// wide unless even the ellipsis alone is wider (it is never empty).
    ///
    /// Cost: none on a hit. On a miss, one shape of the full text (itself
    /// cached) and, only if it does not fit, one shape of `prefix + "…"`;
    /// the ellipsis width comes from a per-style cached shape of `"…"`
    /// alone. The cut point is found by walking the first line's clusters,
    /// not by shaping trial strings; a second prefix is shaped only in the
    /// rare case that kerning against the ellipsis made the first too wide.
    pub fn layout_elided(
        &mut self,
        text: &str,
        style: &TextStyle,
        avail: f32,
        scale: f32,
        how: Elide,
    ) -> Rc<TextLayout> {
        let scale = sane_scale(scale);
        // Keyed (and fitted) at the quantised width, rounded down: two
        // widths in the same 1/64 px step share one entry and both fit.
        let wk = WidthKey::new(Some(if avail.is_finite() { avail } else { 0.0 }));
        let key = self.text_key(text, style, wk.bits(), scale, Mode::Elided(how));
        if let Some(l) = self.texts.get(&key, text) {
            return l;
        }
        let layout = self.elide(text, style, wk.px().unwrap_or(0.0), scale, how);
        self.texts.insert(key, text, Rc::clone(&layout));
        layout
    }

    fn elide(
        &mut self,
        text: &str,
        style: &TextStyle,
        avail: f32,
        scale: f32,
        how: Elide,
    ) -> Rc<TextLayout> {
        let clean: Cow<'_, str> = if text.contains(['\n', '\r', '\t']) {
            Cow::Owned(text.replace(['\n', '\r', '\t'], " "))
        } else {
            Cow::Borrowed(text)
        };
        let full = self.layout_cached(&clean, style, None, scale);
        if full.width() <= avail {
            return full;
        }
        let ellipsis = self.layout_cached("…", style, None, scale);
        let room = avail - ellipsis.width();
        let cuts = full.prefix_advances(&clean);
        if how == Elide::Middle {
            return self.elide_middle(&clean, style, avail, &full, &cuts, &ellipsis);
        }
        // Largest cut whose prefix leaves room for the ellipsis; the
        // advances grow with the cut, so this is a partition point.
        let mut n = cuts.partition_point(|&(_, adv)| adv <= room);
        while n > 0 {
            n -= 1;
            let Some(&(end, _)) = cuts.get(n) else { break };
            let candidate = format!("{}…", clean.get(..end).unwrap_or_default());
            // Trial candidates are shaped, not cached: only the result is.
            let l = self.build_layout(&candidate, style, &[], WidthKey::NONE, scale);
            if l.width() <= avail {
                return Rc::new(l);
            }
        }
        ellipsis
    }

    /// `head…tail`: the head takes up to half of the room left by the
    /// ellipsis and the tail what the head leaves; the tail shrinks if
    /// kerning against the ellipsis made the first candidate too wide.
    fn elide_middle(
        &mut self,
        clean: &str,
        style: &TextStyle,
        avail: f32,
        full: &TextLayout,
        cuts: &[(usize, f32)],
        ellipsis: &Rc<TextLayout>,
    ) -> Rc<TextLayout> {
        let room = (avail - ellipsis.width()).max(0.0);
        let head = cuts.partition_point(|&(_, adv)| adv <= room / 2.0);
        let (head_end, head_adv) = head
            .checked_sub(1)
            .and_then(|i| cuts.get(i))
            .copied()
            .unwrap_or((0, 0.0));
        let tail_room = room - head_adv;
        let first = cuts.partition_point(|&(_, adv)| adv < full.width() - tail_room);
        for &(tail_start, _) in cuts.get(first..).unwrap_or_default() {
            if tail_start < head_end {
                continue;
            }
            let candidate = format!(
                "{}…{}",
                clean.get(..head_end).unwrap_or_default(),
                clean.get(tail_start..).unwrap_or_default()
            );
            let l = self.layout_cached(&candidate, style, None, full.scale());
            if l.width() <= avail {
                return l;
            }
        }
        Rc::clone(ellipsis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_compare_text_so_a_hash_collision_is_a_miss() {
        let mut c = TextCache::new(1 << 20);
        let ts_key = TextKey {
            text: 1,
            style: 2,
            width: 3,
            scale: 4,
            epoch: 0,
            mode: Mode::Plain,
        };
        // Pretend two different texts hash alike: the stored text decides.
        let mut ts = TextSystem::new();
        let st = TextStyle::ui(&rot_theme::Typography::default());
        let l = Rc::new(ts.layout_rich("abc", &st, &[], None, 1.0));
        c.insert(ts_key, "abc", Rc::clone(&l));
        assert!(c.get(&ts_key, "abc").is_some());
        assert!(c.get(&ts_key, "abd").is_none());
    }
}
