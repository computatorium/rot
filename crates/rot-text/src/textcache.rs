use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rot_base::{Lru, LruStats};

use crate::shape::{WidthKey, sane_scale};
use crate::{TextLayout, TextStyle, TextSystem};

pub const DEFAULT_TEXT_CACHE_BYTES: usize = 2 << 20;

const ENTRY_BASE: usize = 512;
const PER_BYTE: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mode {
    Plain,

    Elided(Elide),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Elide {
    End,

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
    text: Box<str>,
    layout: Rc<TextLayout>,
}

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

    pub fn text_cache_stats(&self) -> LruStats {
        self.texts.stats()
    }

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

    pub fn layout_elided(
        &mut self,
        text: &str,
        style: &TextStyle,
        avail: f32,
        scale: f32,
        how: Elide,
    ) -> Rc<TextLayout> {
        let scale = sane_scale(scale);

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

        let mut n = cuts.partition_point(|&(_, adv)| adv <= room);
        while n > 0 {
            n -= 1;
            let Some(&(end, _)) = cuts.get(n) else { break };
            let candidate = format!("{}…", clean.get(..end).unwrap_or_default());

            let l = self.build_layout(&candidate, style, &[], WidthKey::NONE, scale);
            if l.width() <= avail {
                return Rc::new(l);
            }
        }
        ellipsis
    }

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
