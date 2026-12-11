#![forbid(unsafe_code)]
mod cache;
mod fonts;
mod layout;
mod paragraph;
mod raster;
mod segment;
pub mod sfnt;
mod shape;
mod style;
mod textcache;

use parley::{FontContext, Language, LayoutContext};
pub use rot_theme::Rgba;

pub use cache::{CacheStats, GlyphCache};
pub use fonts::{Face, FacePin, Family};
pub use layout::{LineInfo, Motion, TextLayout};
pub use paragraph::Paragraph;
pub use raster::{Canvas, PixelOrder, mul255};
pub use rot_base::LruStats;
pub use segment::{is_grapheme_boundary, next_grapheme, next_word, prev_grapheme, prev_word};
pub use style::{Align, Span, TextStyle};
pub use textcache::{DEFAULT_TEXT_CACHE_BYTES, Elide};

use shape::{WidthKey, env_locale, parse_locale, sane_scale};
use style::Ink;
use textcache::TextCache;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Antialias {
    #[default]
    Grayscale,
    SubpixelRgb,
    SubpixelBgr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderConfig {
    pub antialias: Antialias,

    pub hint_max_px: f32,
}

impl Default for RenderConfig {
    fn default() -> Self {
        RenderConfig {
            antialias: Antialias::Grayscale,
            hint_max_px: 24.0,
        }
    }
}

pub struct TextSystem {
    fcx: FontContext,
    lcx: LayoutContext<Ink>,
    pub(crate) scx: swash::scale::ScaleContext,
    pub(crate) cache: GlyphCache,

    pub(crate) texts: TextCache,

    pub(crate) epoch: u32,

    pub(crate) locale: Option<Language>,
    pub(crate) config: RenderConfig,

    pub(crate) placed: Vec<(cache::GlyphKey, i32, i32)>,

    pub(crate) added: Vec<std::path::PathBuf>,
    pub(crate) pins: std::rc::Rc<std::cell::RefCell<fonts::PinTable>>,
    pub(crate) mono: Option<(u32, std::collections::BTreeSet<String>)>,
    pub(crate) scanned: std::collections::HashMap<std::path::PathBuf, Vec<fonts::Scanned>>,
}

impl Default for TextSystem {
    fn default() -> Self {
        TextSystem::new()
    }
}

pub const DEFAULT_CACHE_BYTES: usize = 4 << 20;

impl TextSystem {
    pub fn new() -> TextSystem {
        TextSystem::with_cache_bytes(DEFAULT_CACHE_BYTES)
    }

    pub fn with_cache_bytes(bytes: usize) -> TextSystem {
        TextSystem::with_budgets(bytes, DEFAULT_TEXT_CACHE_BYTES)
    }

    pub fn with_budgets(glyph_bytes: usize, text_bytes: usize) -> TextSystem {
        rot_base::stats::count(rot_base::stats::Stat::TextSystems);
        TextSystem {
            fcx: FontContext::new(),
            lcx: LayoutContext::new(),
            scx: swash::scale::ScaleContext::new(),
            cache: GlyphCache::new(glyph_bytes),
            texts: TextCache::new(text_bytes),
            epoch: 0,
            locale: env_locale(),
            config: RenderConfig::default(),
            placed: Vec::new(),
            added: Vec::new(),
            pins: Default::default(),
            mono: None,
            scanned: std::collections::HashMap::new(),
        }
    }

    pub fn render_config(&self) -> RenderConfig {
        self.config
    }

    pub fn set_render_config(&mut self, c: RenderConfig) {
        self.config = c;
    }

    pub fn locale(&self) -> Option<String> {
        self.locale.as_ref().map(ToString::to_string)
    }

    pub fn set_locale(&mut self, locale: &str) {
        let new = parse_locale(locale);
        if new != self.locale {
            self.locale = new;
            self.bump_epoch();
        }
    }

    pub(crate) fn epoch(&self) -> u32 {
        self.epoch
    }

    pub(crate) fn bump_epoch(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    pub fn layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f32>,
        scale: f32,
    ) -> TextLayout {
        self.layout_rich(text, style, &[], max_width, scale)
    }

    pub fn layout_rich(
        &mut self,
        text: &str,
        style: &TextStyle,
        spans: &[Span],
        max_width: Option<f32>,
        scale: f32,
    ) -> TextLayout {
        self.build_layout(
            text,
            style,
            spans,
            WidthKey::new(max_width),
            sane_scale(scale),
        )
    }
}
