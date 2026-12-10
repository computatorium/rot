use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use parley::FontContext;
use parley::fontique::{
    Blob, FamilyId, FontInfo, FontInfoOverride, FontStyle, FontWeight, FontWidth, SourceKind,
};

use crate::{TextSystem, sfnt};

#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub style: String,

    pub weight: u16,

    pub italic: bool,
    pub path: PathBuf,

    pub index: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    pub name: String,
    pub faces: Vec<Face>,
}

const PIN_PREFIX: &str = "rot-face:";
const MAX_FACE_BYTES: u64 = 128 << 20;

pub(crate) struct Pinned {
    path: PathBuf,
    index: u32,
    alias: String,
    family: FamilyId,
    attrs: Vec<(FontWidth, FontStyle, FontWeight)>,
}

const POST_FIXED_PITCH_AT: u64 = 12;

fn fixed_pitch(path: &Path, index: u32) -> Option<bool> {
    let b = sfnt::read_range(path, index, b"post", POST_FIXED_PITCH_AT, 4)?;
    Some(u32::from_be_bytes(b.try_into().ok()?) != 0)
}

impl Family {
    fn probe_monospace(&self) -> bool {
        self.faces
            .iter()
            .filter(|f| !f.italic)
            .min_by_key(|f| f.weight.abs_diff(MONO_PROBE_WEIGHT))
            .or(self.faces.first())
            .and_then(|f| fixed_pitch(&f.path, f.index))
            .unwrap_or(false)
    }
}

const MONO_PROBE_WEIGHT: u16 = 400;

impl TextSystem {
    pub fn monospace_families(&mut self) -> Vec<Family> {
        let all = self.families();
        let epoch = self.epoch;
        let names = match self.mono.take() {
            Some((e, names)) if e == epoch => names,
            _ => all
                .iter()
                .filter(|f| f.probe_monospace())
                .map(|f| f.name.clone())
                .collect(),
        };
        let out = all
            .into_iter()
            .filter(|f| names.contains(&f.name))
            .collect();
        self.mono = Some((epoch, names));
        out
    }

    pub fn families(&mut self) -> Vec<Family> {
        let names: Vec<String> = self
            .fcx
            .collection
            .family_names()
            .filter(|n| !n.starts_with(PIN_PREFIX))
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

    pub fn pin_face(&mut self, face: &Face) -> Result<String> {
        if let Some(p) = &self.pinned
            && p.path == face.path
            && p.index == face.index
        {
            return Ok(p.alias.clone());
        }
        self.unpin_face();
        let bytes = rot_sys::fsutil::read_bytes_capped(&face.path, MAX_FACE_BYTES)
            .with_context(|| format!("cannot read {}", face.path.display()))?;
        let alias = format!("{PIN_PREFIX}{}#{}", face.path.display(), face.index);
        let registered = self.fcx.collection.register_fonts(
            Blob::from(bytes),
            Some(FontInfoOverride {
                family_name: Some(&alias),
                ..FontInfoOverride::default()
            }),
        );
        let Some((family, infos)) = registered.into_iter().next() else {
            bail!("{} is not a font file", face.path.display());
        };
        let attrs: Vec<(FontWidth, FontStyle, FontWeight)> = infos
            .iter()
            .map(|f| (f.width(), f.style(), f.weight()))
            .collect();
        let own = infos
            .iter()
            .find(|f| f.index() == face.index)
            .map(|f| (f.width(), f.style(), f.weight()));
        self.pinned = Some(Pinned {
            path: face.path.clone(),
            index: face.index,
            alias: alias.clone(),
            family,
            attrs: attrs.clone(),
        });
        let Some(own) = own else {
            self.unpin_face();
            bail!("{} has no face {}", face.path.display(), face.index);
        };
        for (w, s, t) in attrs.iter().filter(|a| **a != own) {
            self.fcx.collection.unregister_font(family, *w, *s, *t);
        }
        if let Some(p) = &mut self.pinned {
            p.attrs = vec![own];
        }
        self.bump_epoch();
        Ok(alias)
    }

    pub fn unpin_face(&mut self) {
        if let Some(p) = self.pinned.take() {
            for (w, s, t) in p.attrs {
                self.fcx.collection.unregister_font(p.family, w, s, t);
            }
            self.bump_epoch();
        }
    }

    pub fn reload_fonts(&mut self) {
        self.pinned = None;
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

    if !(italic && w == "Regular") {
        parts.push(w);
    }
    if italic {
        parts.push("Italic");
    }
    parts.join(" ")
}
