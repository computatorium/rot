use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use parley::FontContext;
use parley::fontique::{
    Blob, FamilyId, FontInfo, FontInfoOverride, FontStyle, FontWeight, FontWidth, SourceKind,
};

use swash::StringId;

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
        let paths = self.font_paths();
        let mut groups: BTreeMap<String, Vec<Face>> = BTreeMap::new();
        for path in paths {
            let scanned = self
                .scanned
                .entry(path.clone())
                .or_insert_with(|| scan_file(&path));
            for s in scanned.iter() {
                groups
                    .entry(s.family.clone())
                    .or_default()
                    .push(s.face.clone());
            }
        }
        let mut out: Vec<Family> = groups
            .into_iter()
            .map(|(name, mut faces)| {
                faces.sort_by(|a, b| {
                    (a.italic, a.weight, &a.style).cmp(&(b.italic, b.weight, &b.style))
                });
                Family { name, faces }
            })
            .collect();
        out.sort_by_cached_key(|f| f.name.to_lowercase());
        out
    }

    fn font_paths(&mut self) -> BTreeSet<PathBuf> {
        let names: Vec<String> = self
            .fcx
            .collection
            .family_names()
            .filter(|n| !n.starts_with(PIN_PREFIX))
            .map(str::to_owned)
            .collect();
        let mut paths = BTreeSet::new();
        for name in names {
            let Some(info) = self.fcx.collection.family_by_name(&name) else {
                continue;
            };
            for f in info.fonts() {
                if let SourceKind::Path(p) = f.source().kind() {
                    paths.insert(p.to_path_buf());
                }
            }
        }
        paths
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
        self.scanned.clear();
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

pub(crate) struct Scanned {
    family: String,
    face: Face,
}

const NAME_TABLE: &[u8; 4] = b"name";
const OS2_TABLE: &[u8; 4] = b"OS/2";
const OS2_BYTES: u32 = 64;
const OS2_WEIGHT_AT: usize = 4;
const OS2_WIDTH_AT: usize = 6;
const OS2_SELECTION_AT: usize = 62;
const SELECTION_ITALIC: u16 = 1;
const SELECTION_OBLIQUE: u16 = 1 << 9;
const DEFAULT_WEIGHT: u16 = 400;
const WIDTH_RATIOS: [f32; 9] = [0.5, 0.625, 0.75, 0.875, 1.0, 1.125, 1.25, 1.5, 2.0];
const SCAN_TABLES: [(&[u8; 4], u32); 2] = [(NAME_TABLE, u32::MAX), (OS2_TABLE, OS2_BYTES)];

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn name_of(font: &swash::FontRef<'_>, preferred: StringId, fallback: StringId) -> Option<String> {
    let read = |id: StringId| {
        let strings = font.localized_strings();
        let found = strings
            .find_by_id(id, Some("en"))
            .or_else(|| strings.find_by_id(id, None))?;
        let text: String = found.chars().collect();
        let text = text.trim().to_owned();
        (!text.is_empty()).then_some(text)
    };
    read(preferred).or_else(|| read(fallback))
}

fn scan_file(path: &Path) -> Vec<Scanned> {
    (0..sfnt::face_count(path))
        .filter_map(|index| scan_face(path, index))
        .collect()
}

fn scan_face(path: &Path, index: u32) -> Option<Scanned> {
    let data = sfnt::subset(path, index, &SCAN_TABLES)?;
    let font = swash::FontRef::from_index(&data, 0)?;
    let family = name_of(&font, StringId::TypographicFamily, StringId::Family)?;
    let os2 = font.table(swash::tag_from_bytes(OS2_TABLE));
    let field = |at: usize| os2.and_then(|t| be16(t, at));
    let weight = field(OS2_WEIGHT_AT)
        .filter(|w| *w > 0)
        .unwrap_or(DEFAULT_WEIGHT)
        .clamp(1, 1000);
    let width = field(OS2_WIDTH_AT)
        .and_then(|w| usize::from(w).checked_sub(1))
        .and_then(|i| WIDTH_RATIOS.get(i))
        .copied()
        .unwrap_or(1.0);
    let italic =
        field(OS2_SELECTION_AT).is_some_and(|s| s & (SELECTION_ITALIC | SELECTION_OBLIQUE) != 0);
    let style = name_of(&font, StringId::TypographicSubFamily, StringId::SubFamily)
        .unwrap_or_else(|| style_name(weight, width, italic));
    Some(Scanned {
        family,
        face: Face {
            style,
            weight,
            italic,
            path: path.to_path_buf(),
            index,
        },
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
