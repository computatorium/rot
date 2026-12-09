use std::ops::Range;

use parley::{
    FontFamily, FontFamilyName, FontFeature, FontStyle, FontVariation, FontWeight, GenericFamily, Language,
    LineHeight, StyleProperty,
};
use rot_base::stats::{self, Stat};

use crate::style::Ink;
use crate::{Span, TextLayout, TextStyle, TextSystem};

pub(crate) fn sane_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct WidthKey(u32);

impl WidthKey {
    pub const NONE: WidthKey = WidthKey(u32::MAX);

    pub fn new(width: Option<f32>) -> WidthKey {
        match width {
            Some(w) if w.is_finite() => {
                let q = (w.max(0.0) * 64.0).floor().min((u32::MAX - 1) as f32);
                WidthKey(q as u32)
            }
            _ => WidthKey::NONE,
        }
    }

    pub fn px(self) -> Option<f32> {
        (self != WidthKey::NONE).then(|| self.0 as f32 / 64.0)
    }

    pub fn bits(self) -> u32 {
        self.0
    }
}

pub(crate) fn parse_locale(name: &str) -> Option<Language> {
    let base = name.split(['.', '@']).next().unwrap_or("");
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    Language::parse(&base.replace('_', "-")).ok()
}

pub(crate) fn env_locale() -> Option<Language> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|v| std::env::var(v).ok())
        .find(|v| !v.is_empty())
        .and_then(|v| parse_locale(&v))
}

pub(crate) fn clamp_range(text: &str, r: &Range<usize>) -> Range<usize> {
    let fix = |i: usize| {
        let mut i = i.min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let (s, e) = (fix(r.start), fix(r.end));
    s..e.max(s)
}

fn ink_segments(text: &str, spans: &[Span]) -> Vec<(Range<usize>, Ink)> {
    let inked: Vec<(Range<usize>, &Span)> = spans
        .iter()
        .filter(|s| s.color.is_some() || s.background.is_some())
        .map(|s| (clamp_range(text, &s.range), s))
        .filter(|(r, _)| !r.is_empty())
        .collect();
    let mut cuts: Vec<usize> = inked.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(Range<usize>, Ink)> = Vec::new();
    for w in cuts.windows(2) {
        let [a, b] = *w else { continue };
        let covering = || inked.iter().filter(|(r, _)| r.start <= a && b <= r.end);
        let ink = Ink {
            fg: covering().filter_map(|(_, s)| s.color).next_back(),
            bg: covering().filter_map(|(_, s)| s.background).next_back(),
        };
        if ink == Ink::default() {
            continue;
        }
        match out.last_mut() {
            Some((r, last)) if r.end == a && *last == ink => r.end = b,
            _ => out.push((a..b, ink)),
        }
    }
    out
}

fn family_chain<'a>(first: Option<&'a str>, style: &'a TextStyle) -> FontFamily<'a> {
    let mut names: Vec<FontFamilyName<'a>> = first
        .into_iter()
        .chain(style.families.iter().map(String::as_str))
        .map(FontFamilyName::named)
        .collect();
    names.push(FontFamilyName::Generic(if style.monospace {
        GenericFamily::Monospace
    } else {
        GenericFamily::SansSerif
    }));
    names.push(FontFamilyName::Generic(GenericFamily::Emoji));
    FontFamily::List(names.into())
}

fn features_of(style: &TextStyle) -> Vec<FontFeature> {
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
    features
}

impl TextSystem {
    pub(crate) fn build_layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        spans: &[Span],
        width: WidthKey,
        scale: f32,
    ) -> TextLayout {
        stats::count(Stat::Shape);
        let mut b = self.lcx.ranged_builder(&mut self.fcx, text, scale, true);
        b.push_default(StyleProperty::FontFamily(family_chain(None, style)));
        b.push_default(StyleProperty::FontSize(style.size));
        b.push_default(StyleProperty::FontWeight(FontWeight::new(style.weight)));
        if style.italic {
            b.push_default(StyleProperty::FontStyle(FontStyle::Italic));
        }
        b.push_default(StyleProperty::LineHeight(LineHeight::MetricsRelative(
            style.line_height,
        )));
        let features = features_of(style);
        b.push_default(StyleProperty::FontFeatures((&features[..]).into()));
        let variations: Vec<FontVariation> = style
            .variations
            .iter()
            .map(|(t, v)| FontVariation {
                tag: parley::setting::Tag::new(t),
                value: *v,
            })
            .collect();
        b.push_default(StyleProperty::FontVariations((&variations[..]).into()));
        if let Some(l) = &self.locale {
            b.push_default(StyleProperty::Locale(Some(*l)));
        }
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
            if let Some(px) = s.size.filter(|p| p.is_finite() && *p > 0.0) {
                b.push(StyleProperty::FontSize(px), r.clone());
            }
            if let Some(f) = s.family.as_deref() {
                b.push(
                    StyleProperty::FontFamily(family_chain(Some(f), style)),
                    r.clone(),
                );
            }
            if s.underline {
                b.push(StyleProperty::Underline(true), r.clone());
            }
            if s.strikethrough {
                b.push(StyleProperty::Strikethrough(true), r);
            }
        }
        for (r, ink) in ink_segments(text, spans) {
            b.push(StyleProperty::Brush(ink), r);
        }
        let inner = b.build(text);
        TextLayout::new(inner, scale, text.len(), style.align, width)
    }
}
