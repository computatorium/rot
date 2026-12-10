use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use parley::FontContext;
use parley::fontique::{FontInfo, FontStyle, SourceKind};

use crate::TextSystem;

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

const TTC_TAG: &[u8; 4] = b"ttcf";
const POST_TAG: &[u8; 4] = b"post";
const SFNT_HEADER_LEN: usize = 12;
const TABLE_RECORD_LEN: usize = 16;
const MAX_TABLES: usize = 512;
const POST_FIXED_PITCH_AT: u64 = 12;

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn read_at(f: &mut std::fs::File, at: u64, len: usize) -> Option<Vec<u8>> {
    f.seek(SeekFrom::Start(at)).ok()?;
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn fixed_pitch(path: &Path, index: u32) -> Option<bool> {
    let mut f = std::fs::File::open(path).ok()?;
    let head = read_at(&mut f, 0, SFNT_HEADER_LEN)?;
    let base = if head.get(..4)? == TTC_TAG {
        let offsets = read_at(
            &mut f,
            SFNT_HEADER_LEN as u64,
            usize::try_from(index).ok()? * 4 + 4,
        )?;
        u64::from(be32(&offsets, usize::try_from(index).ok()? * 4)?)
    } else {
        0
    };
    let sfnt = read_at(&mut f, base, SFNT_HEADER_LEN)?;
    let tables = usize::from(u16::from_be_bytes([*sfnt.get(4)?, *sfnt.get(5)?])).min(MAX_TABLES);
    let dir = read_at(
        &mut f,
        base + SFNT_HEADER_LEN as u64,
        tables * TABLE_RECORD_LEN,
    )?;
    let record = dir
        .as_chunks::<TABLE_RECORD_LEN>()
        .0
        .iter()
        .find(|r| r.get(..4) == Some(POST_TAG.as_slice()))?;
    let offset = be32(record, 8)?;
    let post = read_at(&mut f, u64::from(offset) + POST_FIXED_PITCH_AT, 4)?;
    Some(be32(&post, 0)? != 0)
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
