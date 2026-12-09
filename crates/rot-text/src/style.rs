//! Text styles: what a paragraph looks like, and per-range changes (spans).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use rot_theme::{Rgba, Typography};

/// The brush carried through parley: foreground and background colour of a
/// range. `None` means "the colour passed to `draw`" / "no background".
///
/// Invariant: overlapping spans are merged *before* they reach parley (see
/// `shape::ink_segments`), because parley lets the last pushed brush replace
/// an earlier one wholesale rather than property by property.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ink {
    pub fg: Option<Rgba>,
    pub bg: Option<Rgba>,
}

/// Paragraph alignment within the layout width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    /// Left for left-to-right text, right for right-to-left.
    #[default]
    Start,
    End,
    Center,
}

/// Font selection and features for a run of text. Construct from theme
/// typography ([`TextStyle::ui`], [`TextStyle::mono`]); callers never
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

    /// A 64-bit hash of every field, for cache keys. Equal styles hash
    /// equal and it never allocates. Floats hash by bit pattern, so `0.0`
    /// and `-0.0` differ, which only costs a spurious miss.
    pub fn key(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.families.hash(&mut h);
        self.size.to_bits().hash(&mut h);
        self.weight.to_bits().hash(&mut h);
        self.italic.hash(&mut h);
        self.monospace.hash(&mut h);
        self.tabular_numerals.hash(&mut h);
        self.ligatures.hash(&mut h);
        self.line_height.to_bits().hash(&mut h);
        self.align.hash(&mut h);
        self.features.hash(&mut h);
        h.finish()
    }
}

/// Style changes for a byte range of rich text. Where spans overlap, each
/// property comes from the last span that sets it, so an underline span
/// never hides a colour span.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub weight: Option<f32>,
    pub italic: Option<bool>,
    pub color: Option<Rgba>,
    /// Size in logical pixels.
    pub size: Option<f32>,
    /// A family tried before the paragraph's own families.
    pub family: Option<String>,
    pub underline: bool,
    pub strikethrough: bool,
    /// Filled behind the glyphs of the range, over the full line box.
    pub background: Option<Rgba>,
}

impl Span {
    /// A span that changes nothing yet.
    pub fn new(range: Range<usize>) -> Span {
        Span {
            range,
            ..Span::default()
        }
    }

    /// IME preedit text: an underline.
    pub fn preedit(range: Range<usize>) -> Span {
        Span::new(range).underline()
    }

    pub fn weight(mut self, w: f32) -> Span {
        self.weight = Some(w);
        self
    }

    pub fn italic(mut self, on: bool) -> Span {
        self.italic = Some(on);
        self
    }

    pub fn color(mut self, c: Rgba) -> Span {
        self.color = Some(c);
        self
    }

    pub fn size(mut self, px: f32) -> Span {
        self.size = Some(px);
        self
    }

    pub fn family(mut self, name: &str) -> Span {
        self.family = Some(name.to_owned());
        self
    }

    pub fn underline(mut self) -> Span {
        self.underline = true;
        self
    }

    pub fn strikethrough(mut self) -> Span {
        self.strikethrough = true;
        self
    }

    pub fn background(mut self, c: Rgba) -> Span {
        self.background = Some(c);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_key_covers_every_field() {
        let base = TextStyle::ui(&Typography::default());
        let k = base.key();
        assert_eq!(k, base.clone().key());
        let variants = [
            base.clone().with_size(base.size + 1.0),
            base.clone().family("Other"),
            base.clone().weight(700),
            base.clone().italic(true),
            base.clone().with_align(Align::Center),
            base.clone().features(&[(*b"smcp", true)]),
            TextStyle {
                monospace: !base.monospace,
                ..base.clone()
            },
            TextStyle {
                tabular_numerals: !base.tabular_numerals,
                ..base.clone()
            },
            TextStyle {
                ligatures: !base.ligatures,
                ..base.clone()
            },
            TextStyle {
                line_height: 1.5,
                ..base.clone()
            },
        ];
        for (i, v) in variants.iter().enumerate() {
            assert_ne!(v.key(), k, "variant {i} hashes like the base");
        }
    }
}
