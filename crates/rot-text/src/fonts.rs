//! Font enumeration and loading: what the system offers, plus files added
//! at run time (to preview a font before installing it).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use parley::FontContext;
use parley::fontique::{FontInfo, FontStyle, SourceKind};

use crate::TextSystem;

/// One face of a family: a file (and the face's index inside a collection
/// file) at one weight and slope.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    /// Typographic style name derived from weight, width and slope
    /// ("Regular", "Bold Italic", "Condensed Light").
    pub style: String,
    /// CSS weight, 1..=1000.
    pub weight: u16,
    /// Italic or oblique.
    pub italic: bool,
    pub path: PathBuf,
    /// Face index inside a `.ttc`/`.otc` collection; 0 otherwise.
    pub index: u32,
}

/// A font family and its faces, upright first, lightest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    pub name: String,
    pub faces: Vec<Face>,
}

impl TextSystem {
    /// Every family the system (Fontconfig) and [`TextSystem::add_font_file`]
    /// offer, by name (case-insensitive). Faces that are not files on disk
    /// are left out.
    pub fn families(&mut self) -> Vec<Family> {
        let names: Vec<String> = self
            .fcx
            .collection
            .family_names()
            .map(str::to_owned)
            .collect();
        let mut out: Vec<Family> = names
            .into_iter()
            .filter_map(|name| {
                let info = self.fcx.collection.family_by_name(&name)?;
                let mut faces: Vec<Face> = info.fonts().iter().filter_map(face_of).collect();
                if faces.is_empty() {
                    return None;
                }
                faces.sort_by(|a, b| {
                    (a.italic, a.weight, &a.style).cmp(&(b.italic, b.weight, &b.style))
                });
                Some(Family { name, faces })
            })
            .collect();
        out.sort_by_cached_key(|f| f.name.to_lowercase());
        out
    }

    /// Make the fonts of a file available to layouts without installing
    /// them; returns the families it provides. Adding a file twice is a
    /// no-op. Not a font file: an error, nothing changes.
    pub fn add_font_file(&mut self, p: &Path) -> Result<Vec<String>> {
        let path = p
            .canonicalize()
            .with_context(|| format!("cannot read {}", p.display()))?;
        if !self.added.contains(&path) {
            self.fcx.collection.load_fonts_from_paths([&path]);
            self.added.push(path.clone());
            self.bump_epoch();
        }
        let names: Vec<String> = self
            .families()
            .into_iter()
            .filter(|f| f.faces.iter().any(|x| x.path == path))
            .map(|f| f.name)
            .collect();
        if names.is_empty() {
            self.added.retain(|a| *a != path);
            bail!("{} is not a font file", p.display());
        }
        Ok(names)
    }

    /// Read the system's fonts again (after `fc-cache`); files added with
    /// [`TextSystem::add_font_file`] that still exist stay.
    pub fn reload_fonts(&mut self) {
        self.added.retain(|p| p.is_file());
        self.fcx = FontContext::new();
        self.fcx.collection.load_fonts_from_paths(&self.added);
        self.bump_epoch();
    }
}

fn face_of(f: &FontInfo) -> Option<Face> {
    let SourceKind::Path(path) = f.source().kind() else {
        return None;
    };
    let weight = rot_base::px(f.weight().value(), 1.0).clamp(1, 1000) as u16;
    let italic = !matches!(f.style(), FontStyle::Normal);
    Some(Face {
        style: style_name(weight, f.width().ratio(), italic),
        weight,
        italic,
        path: path.to_path_buf(),
        index: f.index(),
    })
}

/// "Condensed Bold Italic" from the numbers (the file's own style name is
/// not kept by the font collection).
fn style_name(weight: u16, width: f32, italic: bool) -> String {
    const NAMES: [(u16, &str); 9] = [
        (100, "Thin"),
        (200, "ExtraLight"),
        (300, "Light"),
        (400, "Regular"),
        (500, "Medium"),
        (600, "SemiBold"),
        (700, "Bold"),
        (800, "ExtraBold"),
        (900, "Black"),
    ];
    let w = NAMES
        .iter()
        .min_by_key(|(n, _)| n.abs_diff(weight))
        .map_or("Regular", |(_, s)| s);
    let mut parts: Vec<&str> = Vec::new();
    if width < 0.9 {
        parts.push("Condensed");
    } else if width > 1.1 {
        parts.push("Expanded");
    }
    // "Regular Italic" is just "Italic".
    if !(italic && w == "Regular") {
        parts.push(w);
    }
    if italic {
        parts.push("Italic");
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_names_come_from_weight_width_and_slope() {
        assert_eq!(style_name(400, 1.0, false), "Regular");
        assert_eq!(style_name(400, 1.0, true), "Italic");
        assert_eq!(style_name(700, 1.0, true), "Bold Italic");
        assert_eq!(style_name(310, 0.75, false), "Condensed Light");
        assert_eq!(style_name(900, 1.25, false), "Expanded Black");
    }

    #[test]
    fn a_missing_or_non_font_file_is_refused_and_changes_nothing() {
        let mut ts = TextSystem::new();
        assert!(
            ts.add_font_file(Path::new("/nonexistent/none.ttf"))
                .is_err()
        );
        let dir = std::env::temp_dir().join(format!("rot-text-notfont-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let file = dir.join("x.ttf");
        assert!(rot_sys::fsutil::atomic_write(&file, b"not a font", 0o644).is_ok());
        assert!(ts.add_font_file(&file).is_err());
        assert!(ts.added.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn families_are_sorted_and_stable_across_a_reload() {
        let mut ts = TextSystem::new();
        let fams = ts.families();
        assert!(
            fams.windows(2)
                .all(|w| w[0].name.to_lowercase() <= w[1].name.to_lowercase())
        );
        for f in &fams {
            assert!(!f.faces.is_empty(), "{}", f.name);
            assert!(
                f.faces
                    .windows(2)
                    .all(|w| (w[0].italic, w[0].weight) <= (w[1].italic, w[1].weight))
            );
        }
        ts.reload_fonts();
        assert_eq!(ts.families(), fams);
    }
}
