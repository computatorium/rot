use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::color::Rgba;
use crate::error::ThemeError;
use crate::tokens::Mode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SchemeKind {
    Base16,
    Base24,
}

impl SchemeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SchemeKind::Base16 => "base16",
            SchemeKind::Base24 => "base24",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Scheme {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(rename = "source")]
    pub kind: SchemeKind,
    #[serde(rename = "variant")]
    pub mode: Mode,

    pub colors: BTreeMap<String, Rgba>,
}

impl Scheme {
    pub fn color(&self, slot: &str) -> Option<Rgba> {
        self.colors.get(slot).copied()
    }

    pub fn has_base24(&self) -> bool {
        (0x10..=0x17).all(|i| self.colors.contains_key(&format!("base{i:02X}")))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SchemeSource {
    pub repository: String,
    pub rev: String,
    pub license: String,
}

#[derive(Deserialize)]
struct Raw {
    source: SchemeSource,
    palettes: Vec<Scheme>,
}

#[derive(Debug, Clone)]
pub struct Schemes {
    pub source: SchemeSource,
    schemes: Vec<Scheme>,
}

impl Schemes {
    pub fn from_json(json: &str) -> Result<Schemes, ThemeError> {
        let raw: Raw = serde_json::from_str(json)?;
        for s in &raw.palettes {
            for i in 0..16 {
                let slot = format!("base{i:02X}");
                if !s.colors.contains_key(&slot) {
                    return Err(ThemeError::Invalid(format!(
                        "scheme {}/{} lacks {slot}",
                        s.kind.as_str(),
                        s.id
                    )));
                }
            }
        }
        Ok(Schemes {
            source: raw.source,
            schemes: raw.palettes,
        })
    }

    pub fn load(path: &Path) -> Result<Schemes, ThemeError> {
        let text = crate::error::read_text(path)?;
        Schemes::from_json(&text)
    }

    pub fn list(&self) -> &[Scheme] {
        &self.schemes
    }

    pub fn len(&self) -> usize {
        self.schemes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.schemes.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Scheme> {
        if let Some((kind, rest)) = id.split_once('/') {
            return self
                .schemes
                .iter()
                .find(|s| s.kind.as_str() == kind && s.id == rest);
        }
        let mut found = self.schemes.iter().filter(|s| s.id == id);
        let first = found.next()?;
        Some(
            found
                .find(|s| s.kind == SchemeKind::Base24)
                .unwrap_or(first),
        )
    }
}

impl Schemes {
    pub fn palette(&self, id: &str) -> Result<Option<crate::Palette>, crate::ThemeError> {
        let (kind, bare) = match id.split_once('/') {
            Some((k, rest)) => (Some(k), rest),
            None => (None, id),
        };
        let mut merged: Option<crate::Palette> = None;
        for mode in [Mode::Dark, Mode::Light] {
            let mut candidates = self.schemes.iter().filter(|s| {
                s.id == bare && s.mode == mode && kind.is_none_or(|k| s.kind.as_str() == k)
            });
            let Some(first) = candidates.next() else {
                continue;
            };
            let best = candidates
                .find(|s| s.kind == SchemeKind::Base24)
                .unwrap_or(first);
            let p = crate::Palette::from_base16(best)?;
            match &mut merged {
                None => merged = Some(p),
                Some(m) => {
                    if m.variant(mode).is_none() {
                        match mode {
                            Mode::Dark => m.variants.dark = p.variants.dark,
                            Mode::Light => m.variants.light = p.variants.light,
                        }
                    }
                }
            }
        }
        Ok(merged)
    }
}
