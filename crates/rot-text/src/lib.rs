//! Rot text: font discovery, shaping, layout, glyph cache and rasterization.
//!
//! One implementation per concern (see `docs/ARCHITECTURE.md`, "Native
//! platform"):
//!
//! - fonts and fallback: `fontique` with its Fontconfig backend, so the
//!   system's Fontconfig rules (aliases, substitutions) apply;
//! - shaping, bidi, line breaking and layout: `parley`;
//! - rasterization: `swash` (hinted at small sizes, grayscale by default,
//!   horizontal RGB/BGR subpixel only when configured for an output);
//! - compositing: straight into a `tiny-skia` pixmap (premultiplied RGBA,
//!   or BGRA for `wl_shm` ARGB8888 buffers).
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
//! let layout = ts.layout("Hello", &style, None, 1.5);
//! let caret = layout.caret(5);
//! # let _ = caret;
//! ```

mod cache;
mod fonts;
mod layout;
mod raster;

use std::ops::Range;

use parley::{
    FontContext, FontFamily, FontFamilyName, FontFeature, FontStyle, FontWeight, GenericFamily,
    LayoutContext, LineHeight, StyleProperty,
};
pub use rot_theme::Rgba;
use rot_theme::Typography;

pub use cache::{CacheStats, GlyphCache};
pub use fonts::{Face, Family};
pub use layout::{LineInfo, Motion, TextLayout};
pub use raster::{Canvas, PixelOrder};

/// Text colour carried per span; `None` uses the colour passed to `draw`.
pub(crate) type Brush = Option<Rgba>;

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

/// Paragraph alignment within the layout width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// Left for left-to-right text, right for right-to-left.
    #[default]
    Start,
    End,
    Center,
}

/// Font selection and features for a run of text. Construct from theme
/// typography ([`TextStyle::ui`], [`TextStyle::mono`]) — callers never
/// hard-code family names or sizes.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    /// Preferred families in order; a generic family (sans-serif or
    /// monospace) and Fontconfig fallback follow automatically.
    pub families: Vec<String>,
    /// Size in logical pixels.
    pub size: f32,
    /// CSS weight, 100..=950.
    pub weight: f32,
    pub italic: bool,
    pub monospace: bool,
    /// `tnum`: equal-width digits (tables, counters, clocks).
    pub tabular_numerals: bool,
    /// Standard and contextual ligatures (`liga`, `clig`, `dlig`).
    pub ligatures: bool,
    /// Line height as a multiple of the font's own line height.
    pub line_height: f32,
    pub align: Align,
    /// OpenType features switched on or off in addition to the ones the
    /// fields above imply (a tag listed here wins over them).
    pub features: Vec<([u8; 4], bool)>,
}

impl TextStyle {
    /// The UI face from theme typography.
    pub fn ui(t: &Typography) -> TextStyle {
        TextStyle {
            families: vec![t.ui_family.clone()],
            size: t.ui_size_px,
            weight: 400.0,
            italic: false,
            monospace: false,
            tabular_numerals: false,
            ligatures: t.ligatures,
            line_height: 1.0,
            align: Align::Start,
            features: Vec::new(),
        }
    }

    /// The monospace face from theme typography.
    pub fn mono(t: &Typography) -> TextStyle {
        TextStyle {
            families: vec![t.mono_family.clone()],
            size: t.mono_size_px,
            monospace: true,
            ..TextStyle::ui(t)
        }
    }

    pub fn with_size(mut self, size: f32) -> TextStyle {
        self.size = size;
        self
    }

    /// Use exactly this family first (a generic family and Fontconfig
    /// fallback still follow). Only an application whose subject is fonts
    /// names families; everything else takes them from the theme.
    pub fn family(mut self, name: &str) -> TextStyle {
        self.families = vec![name.to_owned()];
        self
    }

    /// CSS weight (400 regular, 700 bold).
    pub fn weight(mut self, weight: u16) -> TextStyle {
        self.weight = f32::from(weight);
        self
    }

    pub fn italic(mut self, on: bool) -> TextStyle {
        self.italic = on;
        self
    }

    /// Switch OpenType features (`*b"smcp"`, `*b"ss01"`, ..) on or off.
    pub fn features(mut self, f: &[([u8; 4], bool)]) -> TextStyle {
        for &(tag, on) in f {
            match self.features.iter_mut().find(|(t, _)| *t == tag) {
                Some(e) => e.1 = on,
                None => self.features.push((tag, on)),
            }
        }
        self
    }

    pub fn with_align(mut self, align: Align) -> TextStyle {
        self.align = align;
        self
    }
}

/// Style changes for a byte range of rich text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub weight: Option<f32>,
    pub italic: Option<bool>,
    pub color: Option<Rgba>,
}

/// Owns the font database, layout scratch space, the scaler and the glyph
/// cache. One per thread (usually one per application).
pub struct TextSystem {
    fcx: FontContext,
    lcx: LayoutContext<Brush>,
    pub(crate) scx: swash::scale::ScaleContext,
    pub(crate) cache: GlyphCache,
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
    /// System fonts through Fontconfig; a 4 MiB glyph cache.
    pub fn new() -> TextSystem {
        TextSystem::with_cache_bytes(DEFAULT_CACHE_BYTES)
    }

    pub fn with_cache_bytes(bytes: usize) -> TextSystem {
        TextSystem {
            fcx: FontContext::new(),
            lcx: LayoutContext::new(),
            scx: swash::scale::ScaleContext::new(),
            cache: GlyphCache::new(bytes),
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

    pub fn cache_stats(&self) -> CacheStats {
        self.cache.stats()
    }

    /// Lay out plain text. `max_width` (logical px) wraps; `None` keeps one
    /// line per paragraph. `scale` is the output's display scale.
    pub fn layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        max_width: Option<f32>,
        scale: f32,
    ) -> TextLayout {
        self.layout_rich(text, style, &[], max_width, scale)
    }

    /// Lay out text with per-range style changes.
    pub fn layout_rich(
        &mut self,
        text: &str,
        style: &TextStyle,
        spans: &[Span],
        max_width: Option<f32>,
        scale: f32,
    ) -> TextLayout {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        // ROT-GAP(text-dictionary-breaks): parley's `complex-scripts`
        // dictionaries are not compiled in (binary size), so Thai, Lao,
        // Khmer and Myanmar break per character and CJK without word
        // segmentation; a data-file DictionaryProvider would fix this.
        let mut b = self.lcx.ranged_builder(&mut self.fcx, text, scale, true);
        let mut names: Vec<FontFamilyName<'_>> = style
            .families
            .iter()
            .map(|f| FontFamilyName::named(f.as_str()))
            .collect();
        names.push(FontFamilyName::Generic(if style.monospace {
            GenericFamily::Monospace
        } else {
            GenericFamily::SansSerif
        }));
        names.push(FontFamilyName::Generic(GenericFamily::Emoji));
        b.push_default(StyleProperty::FontFamily(FontFamily::List(names.into())));
        b.push_default(StyleProperty::FontSize(style.size));
        b.push_default(StyleProperty::FontWeight(FontWeight::new(style.weight)));
        if style.italic {
            b.push_default(StyleProperty::FontStyle(FontStyle::Italic));
        }
        b.push_default(StyleProperty::LineHeight(LineHeight::MetricsRelative(
            style.line_height,
        )));
        let lig = u16::from(style.ligatures);
        let mut features: Vec<FontFeature> = [
            (*b"liga", lig),
            (*b"clig", lig),
            (*b"dlig", lig),
            (*b"tnum", u16::from(style.tabular_numerals)),
        ]
        .into_iter()
        .map(|(t, v)| FontFeature::new(parley::setting::Tag::new(&t), v))
        .collect();
        for &(tag, on) in &style.features {
            let f = FontFeature::new(parley::setting::Tag::new(&tag), u16::from(on));
            match features.iter_mut().find(|e| e.tag == f.tag) {
                Some(e) => *e = f,
                None => features.push(f),
            }
        }
        b.push_default(StyleProperty::FontFeatures((&features[..]).into()));
        for s in spans {
            let r = clamp_range(text, &s.range);
            if r.is_empty() {
                continue;
            }
            if let Some(w) = s.weight {
                b.push(StyleProperty::FontWeight(FontWeight::new(w)), r.clone());
            }
            if let Some(i) = s.italic {
                let st = if i {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                };
                b.push(StyleProperty::FontStyle(st), r.clone());
            }
            if s.color.is_some() {
                b.push(StyleProperty::Brush(s.color), r);
            }
        }
        let mut inner = b.build(text);
        inner.break_all_lines(max_width.map(|w| w * scale));
        let align = match style.align {
            Align::Start => parley::Alignment::Start,
            Align::End => parley::Alignment::End,
            Align::Center => parley::Alignment::Center,
        };
        if style.align != Align::Start {
            inner.set_alignment(align, parley::AlignmentOptions::default());
        }
        TextLayout::new(inner, scale, text.len())
    }

    /// Lay out one line of `text` so it fits `avail` logical px, cut at a
    /// grapheme boundary and ending in an ellipsis when it does not fit.
    /// Line breaks and tabs become spaces.
    pub fn layout_elided(
        &mut self,
        text: &str,
        style: &TextStyle,
        avail: f32,
        scale: f32,
    ) -> TextLayout {
        let clean;
        let text = if text.contains(['\n', '\r', '\t']) {
            clean = text.replace(['\n', '\r', '\t'], " ");
            clean.as_str()
        } else {
            text
        };
        let full = self.layout(text, style, None, scale);
        if full.width() <= avail {
            return full;
        }
        let mut ends = Vec::new();
        let mut i = 0;
        while i < text.len() {
            i = next_grapheme(text, i);
            ends.push(i);
        }
        // Largest prefix whose text + "…" fits (width grows with the prefix).
        let (mut lo, mut hi) = (0usize, ends.len());
        let mut best: Option<TextLayout> = None;
        while lo < hi {
            let mid = (lo + hi) / 2;
            let end = ends.get(mid).copied().unwrap_or(text.len());
            let cand = format!("{}…", text.get(..end).unwrap_or(text));
            let l = self.layout(&cand, style, None, scale);
            if l.width() <= avail {
                best = Some(l);
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        best.unwrap_or_else(|| self.layout("…", style, None, scale))
    }
}

/// Clamp a span to the text and to char boundaries.
fn clamp_range(text: &str, r: &Range<usize>) -> Range<usize> {
    let fix = |mut i: usize| {
        i = i.min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let (s, e) = (fix(r.start), fix(r.end));
    s..e.max(s)
}

/// Previous grapheme boundary before byte `i` (logical order).
pub fn prev_grapheme(text: &str, i: usize) -> usize {
    use unicode_segmentation::GraphemeCursor;
    let i = i.min(text.len());
    let mut c = GraphemeCursor::new(i, text.len(), true);
    c.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

/// Next grapheme boundary after byte `i` (logical order).
pub fn next_grapheme(text: &str, i: usize) -> usize {
    use unicode_segmentation::GraphemeCursor;
    let i = i.min(text.len());
    let mut c = GraphemeCursor::new(i, text.len(), true);
    c.next_boundary(text, 0)
        .ok()
        .flatten()
        .unwrap_or(text.len())
}

/// Start of the word before byte `i` (skipping separators first).
pub fn prev_word(text: &str, i: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let i = i.min(text.len());
    let mut last = 0;
    for (start, w) in text.split_word_bound_indices() {
        if start >= i {
            break;
        }
        if w.chars().any(char::is_alphanumeric) {
            last = start;
        }
    }
    last
}

/// End of the word after byte `i` (skipping separators first).
pub fn next_word(text: &str, i: usize) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let i = i.min(text.len());
    for (start, w) in text.split_word_bound_indices() {
        let end = start + w.len();
        if end > i && w.chars().any(char::is_alphanumeric) {
            return end;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests;
