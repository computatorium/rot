use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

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

type FaceAttr = (FontWidth, FontStyle, FontWeight);

struct Slot {
    path: PathBuf,
    index: u32,
    alias: String,
    family: FamilyId,
    attr: FaceAttr,
    count: usize,
}

#[derive(Default)]
pub(crate) struct PinTable {
    live: Vec<Slot>,
    released: Vec<Slot>,
}

pub struct FacePin {
    alias: String,
    path: PathBuf,
    index: u32,
    table: Rc<RefCell<PinTable>>,
}

impl FacePin {
    pub fn alias(&self) -> &str {
        &self.alias
    }
}

impl Drop for FacePin {
    fn drop(&mut self) {
        let Ok(mut t) = self.table.try_borrow_mut() else {
            return;
        };
        let Some(at) = t
            .live
            .iter()
            .position(|s| s.path == self.path && s.index == self.index)
        else {
            return;
        };
        if let Some(s) = t.live.get_mut(at) {
            s.count = s.count.saturating_sub(1);
            if s.count > 0 {
                return;
            }
        }
        let slot = t.live.swap_remove(at);
        t.released.push(slot);
    }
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
        self.sweep_pins();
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

    pub fn pin_face(&mut self, face: &Face) -> Result<FacePin> {
        self.sweep_pins();
        let found = {
            let mut t = self.pins.borrow_mut();
            t.live
                .iter_mut()
                .find(|s| s.path == face.path && s.index == face.index)
                .map(|s| {
                    s.count += 1;
                    s.alias.clone()
                })
        };
        let alias = match found {
            Some(alias) => alias,
            None => {
                let alias = format!("{PIN_PREFIX}{}#{}", face.path.display(), face.index);
                let (family, attr) = self.register_pin(&face.path, face.index, &alias)?;
                self.pins.borrow_mut().live.push(Slot {
                    path: face.path.clone(),
                    index: face.index,
                    alias: alias.clone(),
                    family,
                    attr,
                    count: 1,
                });
                self.bump_epoch();
                alias
            }
        };
        Ok(FacePin {
            alias,
            path: face.path.clone(),
            index: face.index,
            table: Rc::clone(&self.pins),
        })
    }

    fn register_pin(
        &mut self,
        path: &Path,
        index: u32,
        alias: &str,
    ) -> Result<(FamilyId, FaceAttr)> {
        let bytes = rot_sys::fsutil::read_bytes_capped(path, MAX_FACE_BYTES)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let registered = self.fcx.collection.register_fonts(
            Blob::from(bytes),
            Some(FontInfoOverride {
                family_name: Some(alias),
                ..FontInfoOverride::default()
            }),
        );
        let Some((family, infos)) = registered.into_iter().next() else {
            bail!("{} is not a font file", path.display());
        };
        let attr_of = |f: &FontInfo| (f.width(), f.style(), f.weight());
        let own = infos.iter().find(|f| f.index() == index).map(attr_of);
        for attr in infos.iter().map(attr_of).filter(|a| Some(*a) != own) {
            self.fcx
                .collection
                .unregister_font(family, attr.0, attr.1, attr.2);
        }
        let Some(own) = own else {
            bail!("{} has no face {index}", path.display());
        };
        Ok((family, own))
    }

    fn sweep_pins(&mut self) {
        let released = std::mem::take(&mut self.pins.borrow_mut().released);
        if released.is_empty() {
            return;
        }
        for s in released {
            self.fcx
                .collection
                .unregister_font(s.family, s.attr.0, s.attr.1, s.attr.2);
        }
        self.bump_epoch();
    }

    pub fn reload_fonts(&mut self) {
        let live = {
            let mut t = self.pins.borrow_mut();
            t.released.clear();
            std::mem::take(&mut t.live)
        };
        self.added.retain(|p| p.is_file());
        self.fcx = FontContext::new();
        self.fcx.collection.load_fonts_from_paths(&self.added);
        for mut s in live {
            if let Ok((family, attr)) = self.register_pin(&s.path, s.index, &s.alias) {
                s.family = family;
                s.attr = attr;
                self.pins.borrow_mut().live.push(s);
            }
        }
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
