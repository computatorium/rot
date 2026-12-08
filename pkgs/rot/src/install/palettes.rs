//! Palettes and accent colours of the `rot` theme, from /etc/rot/palettes.json.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::install::selection::Mode;

pub const PALETTES_JSON: &str = "/etc/rot/palettes.json";
/// `accent` value that keeps the palette's own accent.
pub const PALETTE_ACCENT: &str = "palette";

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub mode: Mode,
    /// base00 to base0F.
    pub colors: [Rgb; 16],
    pub accent: Rgb,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub id: String,
    pub name: String,
    pub source: String,
    pub variants: Vec<Variant>,
}

impl Palette {
    /// The variant shown in `mode`, or the palette's only one.
    pub fn variant(&self, mode: Mode) -> &Variant {
        self.variants
            .iter()
            .find(|v| v.mode == mode)
            .unwrap_or(&self.variants[0])
    }

    pub fn has(&self, mode: Mode) -> bool {
        self.variants.iter().any(|v| v.mode == mode)
    }

    /// The mode this palette requires, when it has only one variant.
    pub fn only_mode(&self) -> Option<Mode> {
        (self.variants.len() == 1).then(|| self.variants[0].mode)
    }

    pub fn kind(&self) -> String {
        let modes: Vec<&str> = self.variants.iter().map(|v| v.mode.id()).collect();
        format!("{}, {}", self.source, modes.join(" and "))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Accent {
    pub id: String,
    pub name: String,
    pub color: Rgb,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Palettes {
    pub default_palette: String,
    pub default_accent: String,
    pub palettes: Vec<Palette>,
    pub accents: Vec<Accent>,
}

impl Palettes {
    pub fn palette(&self, id: &str) -> Option<&Palette> {
        self.palettes.iter().find(|p| p.id == id)
    }

    pub fn accent(&self, id: &str) -> Option<&Accent> {
        self.accents.iter().find(|a| a.id == id)
    }

    /// The colour an accent setting shows with a palette variant.
    pub fn accent_color(&self, accent: &str, v: &Variant) -> Option<Rgb> {
        if accent == PALETTE_ACCENT {
            return Some(v.accent);
        }
        self.accent(accent)
            .map(|a| a.color)
            .or_else(|| parse_hex(accent))
    }

    pub fn accent_name(&self, accent: &str) -> String {
        if accent == PALETTE_ACCENT {
            return "The palette's own".into();
        }
        self.accent(accent)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| accent.to_string())
    }
}

#[derive(Deserialize)]
struct RawDefault {
    palette: String,
    accent: String,
}

#[derive(Deserialize)]
struct RawPalette {
    id: String,
    name: String,
    source: String,
    variant: String,
    colors: BTreeMap<String, String>,
    accent: String,
}

#[derive(Deserialize)]
struct RawAccent {
    id: String,
    name: String,
    color: String,
}

#[derive(Deserialize)]
struct Raw {
    default: RawDefault,
    palettes: Vec<RawPalette>,
    accents: Vec<RawAccent>,
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((c(0)?, c(2)?, c(4)?))
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

/// A palette that has a dark and a light variant is named once, without the variant.
fn base_name(name: &str) -> &str {
    name.strip_suffix(" Dark")
        .or_else(|| name.strip_suffix(" Light"))
        .unwrap_or(name)
}

pub fn parse(text: &str) -> Result<Palettes> {
    let raw: Raw = serde_json::from_str(text).context("not a valid palettes file")?;
    let mut palettes: Vec<Palette> = Vec::new();
    for p in raw.palettes {
        let mode = match p.variant.as_str() {
            "dark" => Mode::Dark,
            "light" => Mode::Light,
            other => bail!("palette {}: unknown variant \"{other}\"", p.id),
        };
        let mut colors = [(0, 0, 0); 16];
        for (i, c) in colors.iter_mut().enumerate() {
            let key = format!("base0{i:X}");
            let v = p
                .colors
                .get(&key)
                .with_context(|| format!("palette {}: {key} is missing", p.id))?;
            *c = parse_hex(v)
                .with_context(|| format!("palette {}: {key} is not a #rrggbb colour", p.id))?;
        }
        let accent = parse_hex(&p.accent)
            .with_context(|| format!("palette {}: its accent is not a #rrggbb colour", p.id))?;
        let variant = Variant {
            mode,
            colors,
            accent,
        };
        match palettes.iter_mut().find(|x| x.id == p.id) {
            Some(x) => {
                if x.has(mode) {
                    bail!("palette {} has two {} variants", p.id, mode.id());
                }
                x.name = base_name(&p.name).to_string();
                x.variants.push(variant);
                x.variants.sort_by_key(|v| v.mode != Mode::Dark);
            }
            None => palettes.push(Palette {
                id: p.id,
                name: p.name,
                source: p.source,
                variants: vec![variant],
            }),
        }
    }
    let mut accents = Vec::new();
    for a in raw.accents {
        let color = parse_hex(&a.color)
            .with_context(|| format!("accent {}: {} is not a #rrggbb colour", a.id, a.color))?;
        accents.push(Accent {
            id: a.id,
            name: a.name,
            color,
        });
    }
    accents.sort_by(|a, b| a.name.cmp(&b.name));
    let out = Palettes {
        default_palette: raw.default.palette,
        default_accent: raw.default.accent,
        palettes,
        accents,
    };
    if out.palette(&out.default_palette).is_none() {
        bail!("the default palette {} is not listed", out.default_palette);
    }
    if out.default_accent != PALETTE_ACCENT && out.accent(&out.default_accent).is_none() {
        bail!("the default accent {} is not listed", out.default_accent);
    }
    Ok(out)
}

/// `None` when the file does not exist (a system without the `rot` theme's palettes).
pub fn load(path: &Path) -> Result<Option<Palettes>> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
