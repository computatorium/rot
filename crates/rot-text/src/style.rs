use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use rot_theme::{Rgba, Typography};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ink {
    pub fg: Option<Rgba>,
    pub bg: Option<Rgba>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    #[default]
    Start,
    End,
    Center,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub families: Vec<String>,

    pub size: f32,

    pub weight: f32,
    pub italic: bool,
    pub monospace: bool,

    pub tabular_numerals: bool,

    pub ligatures: bool,

    pub line_height: f32,
    pub align: Align,

    pub features: Vec<([u8; 4], bool)>,

    pub variations: Vec<([u8; 4], f32)>,
}

impl TextStyle {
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
            variations: Vec::new(),
        }
    }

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

    pub fn family(mut self, name: &str) -> TextStyle {
        self.families = vec![name.to_owned()];
        self
    }

    pub fn weight(mut self, weight: u16) -> TextStyle {
        self.weight = f32::from(weight);
        self
    }

    pub fn italic(mut self, on: bool) -> TextStyle {
        self.italic = on;
        self
    }

    pub fn features(mut self, f: &[([u8; 4], bool)]) -> TextStyle {
        for &(tag, on) in f {
            match self.features.iter_mut().find(|(t, _)| *t == tag) {
                Some(e) => e.1 = on,
                None => self.features.push((tag, on)),
            }
        }
        self
    }

    pub fn variations(mut self, v: &[([u8; 4], f32)]) -> TextStyle {
        for &(tag, value) in v {
            match self.variations.iter_mut().find(|(t, _)| *t == tag) {
                Some(e) => e.1 = value,
                None => self.variations.push((tag, value)),
            }
        }
        self
    }

    pub fn with_align(mut self, align: Align) -> TextStyle {
        self.align = align;
        self
    }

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
        for (tag, v) in &self.variations {
            tag.hash(&mut h);
            v.to_bits().hash(&mut h);
        }
        h.finish()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub weight: Option<f32>,
    pub italic: Option<bool>,
    pub color: Option<Rgba>,

    pub size: Option<f32>,

    pub family: Option<String>,
    pub underline: bool,
    pub strikethrough: bool,

    pub background: Option<Rgba>,
}

impl Span {
    pub fn new(range: Range<usize>) -> Span {
        Span {
            range,
            ..Span::default()
        }
    }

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
