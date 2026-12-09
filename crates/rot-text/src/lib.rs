//! Rot text: font discovery, shaping, layout, caches and rasterization.
//!
//! One implementation per concern (see `docs/ARCHITECTURE.md`, "Native
//! platform"). The decisions, so they are made once:
//!
//! - **Fonts and fallback:** `fontique` with its Fontconfig backend, so the
//!   system's aliases and substitutions apply. The default *locale*
//!   ([`TextSystem::set_locale`], initially from `LC_ALL`/`LC_MESSAGES`/
//!   `LANG`) is passed to parley, so Han unification picks the regional
//!   face where Fontconfig distinguishes them. The family chain is: the
//!   style's families, a generic sans-serif or monospace family, then emoji.
//! - **Shaping, bidi, segmentation, line breaking:** `parley`, with its
//!   `complex-scripts` dictionaries compiled in, so Thai, Lao, Khmer,
//!   Myanmar and CJK break at word boundaries.
//! - **Rasterization:** `swash`. Hinting applies at or below 24 physical
//!   px. Anti-aliasing is grayscale unless the output is an unrotated,
//!   scale-1 horizontal RGB/BGR panel ([`RenderConfig`]).
//! - **Glyphs are cached as per-glyph masks, with no atlas.** Rot
//!   composites on the CPU into shared memory, so a texture atlas buys
//!   nothing. Horizontal subpixel *positioning* uses 4 buckets; the
//!   vertical position snaps to the baseline pixel. The cache is a
//!   byte-bounded [`rot_base::Lru`] (4 MiB).
//! - **Compositing:** straight into a premultiplied RGBA or BGRA buffer
//!   ([`Canvas`]); backgrounds first, then glyphs, then underline and
//!   strikethrough from the font's own decoration metrics.
//! - **Rich text** is [`Span`]s: weight, italic, colour, size, family,
//!   underline, strikethrough and background. IME preedit is an underline
//!   span ([`Span::preedit`]).
//! - **Editing geometry** (`hit`, `caret`, `selection_rects`, `move_caret`)
//!   is parley's, with logical-order helpers in [`next_grapheme`] and
//!   friends.
//!
//! # Three ways to get a layout
//!
//! | Use | API | Shapes when |
//! |---|---|---|
//! | one-off | [`TextSystem::layout`], [`TextSystem::layout_rich`] | every call |
//! | repeated plain text (cells, labels, titles) | [`TextSystem::layout_cached`], [`TextSystem::layout_elided`] | first sight of `(text, style, width, scale)`; a hit allocates nothing |
//! | one widget's own text | [`Paragraph`] | text, style, spans, scale or fonts change; a width change only re-breaks |
//!
//! The shaped-text cache is a 2 MiB [`rot_base::Lru`] keyed by `Copy`
//! values, with the text stored to verify hits, and invalidated by an
//! epoch that font and locale changes bump.
//!
//! Layouts are built at a *display scale*: all internal coordinates are
//! physical pixels, so glyphs are shaped and rasterized at their real size
//! on fractional-scale outputs. Every measurement accessor returns logical
//! pixels (physical / scale).
//!
//! ```no_run
//! use rot_text::{TextSystem, TextStyle};
//! let mut ts = TextSystem::new();
//! let style = TextStyle::ui(&rot_theme::Typography::default());
//! let layout = ts.layout_cached("Hello", &style, None, 1.5);
//! let caret = layout.caret(5);
//! # let _ = caret;
//! ```

mod cache;
mod fonts;
mod layout;
mod paragraph;
mod raster;
mod segment;
mod shape;
mod style;
mod textcache;

use parley::{FontContext, Language, LayoutContext};
pub use rot_theme::Rgba;

pub use cache::{CacheStats, GlyphCache};
pub use fonts::{Face, Family};
pub use layout::{LineInfo, Motion, TextLayout};
pub use paragraph::Paragraph;
pub use raster::{Canvas, PixelOrder};
pub use rot_base::LruStats;
pub use segment::{is_grapheme_boundary, next_grapheme, next_word, prev_grapheme, prev_word};
pub use style::{Align, Span, TextStyle};
pub use textcache::{DEFAULT_TEXT_CACHE_BYTES, Elide};

use shape::{WidthKey, env_locale, parse_locale, sane_scale};
use style::Ink;
use textcache::TextCache;

/// An axis-aligned rectangle in logical pixels.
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

/// Anti-aliasing of glyph masks.
///
/// Subpixel rendering is a per-output decision: it is only correct on an
/// unrotated LCD panel with a known horizontal stripe order at integer
/// scale. Never enable it for rotated, HiDPI or OLED outputs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Antialias {
    #[default]
    Grayscale,
    SubpixelRgb,
    SubpixelBgr,
}

/// Rasterization settings for one output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderConfig {
    pub antialias: Antialias,
    /// Glyphs at or below this physical pixel size are hinted.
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

/// Owns the font database, layout scratch space, the scaler and the glyph
/// cache. One per thread (usually one per application).
pub struct TextSystem {
    fcx: FontContext,
    lcx: LayoutContext<Ink>,
    pub(crate) scx: swash::scale::ScaleContext,
    pub(crate) cache: GlyphCache,
    /// Shaped-text cache ([`TextSystem::layout_cached`]).
    pub(crate) texts: TextCache,
    /// Bumped when fonts or locale change; part of every text cache key and
    /// of every retained [`Paragraph`].
    pub(crate) epoch: u32,
    /// Default locale for script-dependent font choice and line breaking.
    pub(crate) locale: Option<Language>,
    pub(crate) config: RenderConfig,
    /// Scratch: placed glyphs of the run being drawn.
    pub(crate) placed: Vec<(cache::GlyphKey, i32, i32)>,
    /// Font files added at run time ([`TextSystem::add_font_file`]).
    pub(crate) added: Vec<std::path::PathBuf>,
}

impl Default for TextSystem {
    fn default() -> Self {
        TextSystem::new()
    }
}

/// Default glyph cache budget.
pub const DEFAULT_CACHE_BYTES: usize = 4 << 20;

impl TextSystem {
    /// System fonts through Fontconfig, the locale of the environment, a
    /// 4 MiB glyph cache and a 2 MiB shaped-text cache.
    pub fn new() -> TextSystem {
        TextSystem::with_cache_bytes(DEFAULT_CACHE_BYTES)
    }

    /// Like [`TextSystem::new`] with a glyph cache of `bytes`.
    pub fn with_cache_bytes(bytes: usize) -> TextSystem {
        TextSystem::with_budgets(bytes, DEFAULT_TEXT_CACHE_BYTES)
    }

    /// Like [`TextSystem::new`] with explicit byte budgets for the glyph
    /// mask cache and the shaped-text cache.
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
        }
    }

    pub fn render_config(&self) -> RenderConfig {
        self.config
    }

    /// Set the rasterization policy for the output being drawn next. Cached
    /// glyphs are keyed by mode, so switching outputs does not thrash.
    pub fn set_render_config(&mut self, c: RenderConfig) {
        self.config = c;
    }

    /// The default locale (BCP 47, `None` when unset).
    pub fn locale(&self) -> Option<String> {
        self.locale.as_ref().map(ToString::to_string)
    }

    /// Set the default locale: it picks the regional face for unified Han
    /// (`ja` vs `zh-CN`), and steers fallback and line breaking. Accepts
    /// BCP 47 (`zh-CN`) and POSIX (`ja_JP.UTF-8`) names; `C`, `POSIX`, the
    /// empty string and anything unparsable clear it. Layouts made before
    /// are not changed; cached ones and retained [`Paragraph`]s are rebuilt
    /// on next use.
    pub fn set_locale(&mut self, locale: &str) {
        let new = parse_locale(locale);
        if new != self.locale {
            self.locale = new;
            self.bump_epoch();
        }
    }

    /// The font/locale generation (see [`TextSystem::bump_epoch`]).
    pub(crate) fn epoch(&self) -> u32 {
        self.epoch
    }

    /// Invalidate everything shaped so far: called when the font set or the
    /// locale changes. Cache keys and paragraphs carry the epoch, so stale
    /// layouts are never found again and age out of the LRU.
    pub(crate) fn bump_epoch(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// Lay out plain text once, uncached. `max_width` (logical px) wraps;
    /// `None` keeps one line per paragraph. `scale` is the output's display
    /// scale. Repeated text should use [`TextSystem::layout_cached`] or a
    /// [`Paragraph`].
    pub fn layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f32>,
        scale: f32,
    ) -> TextLayout {
        self.layout_rich(text, style, &[], max_width, scale)
    }

    /// Lay out text with per-range style changes, once, uncached.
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

#[cfg(test)]
mod tests;
