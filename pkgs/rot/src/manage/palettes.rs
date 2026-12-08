//! The palettes and accents of `/etc/rot/palettes.json` (written by
//! modules/appearance from themes/palettes) and the appearance a generation
//! was built with (`<generation>/rot/appearance.json`).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

pub const PALETTES_JSON: &str = "/etc/rot/palettes.json";
pub const CURRENT_APPEARANCE: &str = "/run/current-system/rot/appearance.json";

#[derive(Clone, Debug, Deserialize)]
pub struct Palettes {
    pub palettes: Vec<Entry>,
    pub accents: Vec<Accent>,
}

/// One variant (dark or light) of a palette; ids repeat across variants.
#[derive(Clone, Debug, Deserialize)]
pub struct Entry {
    pub id: String,
    #[serde(default)]
    pub scheme: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    pub variant: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Accent {
    pub id: String,
    pub color: String,
}

/// `<generation>/rot/appearance.json`.
#[derive(Clone, Debug, Deserialize)]
pub struct Appearance {
    pub theme: String,
    pub palette: String,
    pub accent: String,
    pub mode: String,
    pub modes: Vec<String>,
    #[serde(default)]
    pub variants: BTreeMap<String, Variant>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Variant {
    pub name: String,
    #[serde(default)]
    pub roles: BTreeMap<String, serde_json::Value>,
}

impl Variant {
    pub fn role(&self, name: &str) -> Option<&str> {
        self.roles.get(name).and_then(serde_json::Value::as_str)
    }
}

impl Appearance {
    pub fn load(path: &Path) -> Result<Appearance> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))
    }

    /// The appearance of a system generation (its top-level directory).
    pub fn of_generation(root: &Path) -> Result<Appearance> {
        Appearance::load(&root.join("rot/appearance.json"))
    }
}

impl Palettes {
    pub fn load() -> Result<Palettes> {
        Palettes::load_from(Path::new(PALETTES_JSON))
    }

    pub fn load_from(path: &Path) -> Result<Palettes> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))
    }

    /// The variants of a palette id, dark first.
    pub fn variants(&self, id: &str) -> Vec<&Entry> {
        let mut v: Vec<&Entry> = self.palettes.iter().filter(|e| e.id == id).collect();
        v.sort_by_key(|e| e.variant != "dark");
        v
    }

    /// Palette ids, sorted, each once.
    pub fn ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.palettes.iter().map(|e| e.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Why `id` is not a palette, or `None`.
    pub fn palette_problem(&self, id: &str) -> Option<String> {
        if self.palettes.iter().any(|e| e.id == id) {
            return None;
        }
        if let Some(e) = self.palettes.iter().find(|e| e.scheme == id) {
            return Some(format!(
                "`{id}` is the {} variant of palette `{}`: use `rot theme set {} --mode {}`",
                e.variant, e.id, e.id, e.variant
            ));
        }
        let close = suggest(self.ids(), id);
        Some(if close.is_empty() {
            format!("unknown palette `{id}`; `rot theme list` shows every palette")
        } else {
            format!(
                "unknown palette `{id}`; close matches: {}",
                close.join(", ")
            )
        })
    }

    /// Why `accent` is not an accent, or `None`.
    pub fn accent_problem(&self, accent: &str) -> Option<String> {
        if accent == "palette" || is_hex(accent) || self.accents.iter().any(|a| a.id == accent) {
            return None;
        }
        let named: Vec<&str> = self.accents.iter().map(|a| a.id.as_str()).collect();
        let close = suggest(named.clone(), accent);
        Some(format!(
            "`{accent}` is not an accent: use `palette`, `#rrggbb` or one of {}{}",
            named.join(", "),
            if close.is_empty() {
                String::new()
            } else {
                format!(" (did you mean {}?)", close.join(", "))
            }
        ))
    }

    /// Why `mode` cannot be used with palette `id`, or `None`.
    pub fn mode_problem(&self, id: &str, mode: &str) -> Option<String> {
        let variants = self.variants(id);
        if variants.is_empty() || variants.iter().any(|e| e.variant == mode) {
            return None;
        }
        Some(format!(
            "the {} palette has only a {} variant, not {mode}",
            id, variants[0].variant
        ))
    }
}

pub fn is_hex(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

fn channel(hex: &str, i: usize) -> Option<f64> {
    let v = u8::from_str_radix(hex.get(1 + 2 * i..3 + 2 * i)?, 16).ok()?;
    let c = f64::from(v) / 255.0;
    Some(if c <= 0.039_28 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    })
}

/// WCAG relative luminance of `#rrggbb`.
pub fn luminance(hex: &str) -> Option<f64> {
    if !is_hex(hex) {
        return None;
    }
    Some(0.2126 * channel(hex, 0)? + 0.7152 * channel(hex, 1)? + 0.0722 * channel(hex, 2)?)
}

/// WCAG contrast ratio of two `#rrggbb` colours.
pub fn contrast(a: &str, b: &str) -> Option<f64> {
    let (la, lb) = (luminance(a)?, luminance(b)?);
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    Some((hi + 0.05) / (lo + 0.05))
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            row.push((prev[j + 1] + 1).min(row[j] + 1).min(prev[j] + cost));
        }
        prev = row;
    }
    prev[b.len()]
}

/// Up to six ids close to `wanted`: containing it, or within three edits.
pub fn suggest<'a>(ids: Vec<&'a str>, wanted: &str) -> Vec<&'a str> {
    let w = wanted.to_ascii_lowercase();
    let mut scored: Vec<(usize, &str)> = ids
        .into_iter()
        .map(|id| {
            let d = if id.contains(&w) || (id.len() >= 4 && w.contains(id)) {
                0
            } else {
                distance(&w, id)
            };
            (d, id)
        })
        .filter(|(d, _)| *d <= 3)
        .collect();
    scored.sort_unstable();
    scored.into_iter().take(6).map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_extremes() {
        let c = contrast("#000000", "#ffffff").unwrap();
        assert!((c - 21.0).abs() < 1e-9);
        assert!(contrast("#000000", "nope").is_none());
    }

    #[test]
    fn suggestions() {
        let ids = vec!["gruvbox", "gruvbox-hard", "nord", "x"];
        assert_eq!(suggest(ids.clone(), "grubox"), vec!["gruvbox"]);
        assert_eq!(suggest(ids, "gruv"), vec!["gruvbox", "gruvbox-hard"]);
    }
}
