//! The palettes, accents and fonts of `/etc/rot/palettes.json` (written by
//! modules/appearance from themes/palettes and themes/fonts.nix) and the
//! appearance a generation was built with (`<generation>/rot/appearance.json`).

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
    #[serde(default)]
    pub fonts: Option<FontCatalog>,
}

/// The font roles of `rot.appearance.fonts`, in display order.
pub const FONT_ROLES: [&str; 4] = ["ui", "monospace", "serif", "emoji"];

/// Rot's font catalog (themes/fonts.nix).
#[derive(Clone, Debug, Deserialize)]
pub struct FontCatalog {
    pub sizes: FontSizes,
    pub families: Vec<Font>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct FontSizes {
    pub min: u64,
    pub max: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Font {
    pub id: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub note: String,
}

impl FontCatalog {
    /// The fonts of one role, sorted by id.
    pub fn of_role(&self, role: &str) -> Vec<&Font> {
        let mut v: Vec<&Font> = self
            .families
            .iter()
            .filter(|f| f.category == role)
            .collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    /// Why `id` is not a font of `role`, or `None`.
    pub fn font_problem(&self, role: &str, id: &str) -> Option<String> {
        let ids: Vec<&str> = self.of_role(role).iter().map(|f| f.id.as_str()).collect();
        if ids.contains(&id) {
            return None;
        }
        if let Some(f) = self.families.iter().find(|f| f.id == id) {
            return Some(format!(
                "`{id}` is a {} font, not a {role} font; {role} fonts: {}",
                f.category,
                ids.join(", ")
            ));
        }
        let close = suggest(ids.clone(), id);
        Some(format!(
            "`{id}` is not in Rot's font catalog{}; `rot theme fonts {role}` lists the {role} \
             fonts",
            if close.is_empty() {
                String::new()
            } else {
                format!(" (close matches: {})", close.join(", "))
            }
        ))
    }

    /// Why `size` is not an allowed font size, or `None`.
    pub fn size_problem(&self, size: u64) -> Option<String> {
        (size < self.sizes.min || size > self.sizes.max).then(|| {
            format!(
                "the font size is a whole number of points from {} to {}, not {size}",
                self.sizes.min, self.sizes.max
            )
        })
    }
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
    #[serde(default)]
    pub fonts: Option<AppearanceFonts>,
}

/// The fonts a generation was built with: catalog ids per role, the size in
/// points, the fallback coverage and the fontconfig family per role.
#[derive(Clone, Debug, Deserialize)]
pub struct AppearanceFonts {
    pub ui: String,
    pub monospace: String,
    pub serif: String,
    pub emoji: String,
    pub size: u64,
    pub coverage: String,
    #[serde(default)]
    pub families: BTreeMap<String, String>,
}

impl AppearanceFonts {
    /// The catalog id of a role (one of [`FONT_ROLES`]).
    pub fn id(&self, role: &str) -> Option<&str> {
        match role {
            "ui" => Some(&self.ui),
            "monospace" => Some(&self.monospace),
            "serif" => Some(&self.serif),
            "emoji" => Some(&self.emoji),
            _ => None,
        }
    }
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
    fn font_catalog() {
        let c: FontCatalog = serde_json::from_str(
            r#"{"defaults": {"ui": "inter", "size": 10}, "sizes": {"min": 6, "max": 24},
                "families": [
                  {"id": "inter", "name": "Inter", "family": "Inter", "category": "ui"},
                  {"id": "hack", "name": "Hack", "family": "Hack", "category": "monospace"}]}"#,
        )
        .unwrap();
        assert!(c.font_problem("ui", "inter").is_none());
        assert!(
            c.font_problem("ui", "hack")
                .unwrap()
                .contains("monospace font")
        );
        assert!(c.font_problem("ui", "intr").unwrap().contains("inter"));
        assert!(c.size_problem(10).is_none());
        assert!(c.size_problem(30).is_some());
    }

    #[test]
    fn suggestions() {
        let ids = vec!["gruvbox", "gruvbox-hard", "nord", "x"];
        assert_eq!(suggest(ids.clone(), "grubox"), vec!["gruvbox"]);
        assert_eq!(suggest(ids, "gruv"), vec!["gruvbox", "gruvbox-hard"]);
    }
}
