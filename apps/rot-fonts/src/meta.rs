use std::collections::BTreeSet;
use std::path::Path;

use rot_text::sfnt;
use serde::{Deserialize, Serialize};
use swash::text::Script;
use swash::{FontRef, StringId};

const MAX_FONT_BYTES: u64 = 128 << 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Axis {
    pub tag: String,
    pub name: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feature {
    pub tag: [u8; 4],
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub full_name: String,
    pub postscript: String,
    pub version: String,
    pub designer: String,
    pub vendor: String,
    pub license: String,
    pub license_url: String,
    pub copyright: String,
    pub glyphs: u16,
    pub mono: bool,
    pub scripts: Vec<&'static str>,
    pub features: Vec<Feature>,
    pub axes: Vec<Axis>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Traits {
    pub mono: bool,
    pub variable: bool,
    pub class: u8,
    pub scripts: Vec<String>,
}

pub fn read_file(path: &Path) -> Option<Vec<u8>> {
    rot_sys::fsutil::read_bytes_capped(path, MAX_FONT_BYTES).ok()
}

fn text(font: &FontRef<'_>, id: StringId) -> String {
    font.localized_strings()
        .find_by_id(id, Some("en"))
        .map(|s| s.chars().collect::<String>())
        .unwrap_or_default()
}

fn scripts_of(font: &FontRef<'_>) -> Vec<&'static str> {
    let set: BTreeSet<&'static str> = font
        .writing_systems()
        .filter_map(|w| w.script())
        .map(Script::name)
        .filter(|n| *n != "Common" && *n != "Inherited")
        .collect();
    set.into_iter().collect()
}

fn tag_text(tag: swash::Tag) -> String {
    tag.to_be_bytes().iter().map(|b| char::from(*b)).collect()
}

const OS2: swash::Tag = swash::tag_from_bytes(b"OS/2");
const FAMILY_CLASS_OFFSET: usize = 30;

fn family_class(font: &FontRef<'_>) -> u8 {
    font.table(OS2)
        .and_then(|t| t.get(FAMILY_CLASS_OFFSET))
        .copied()
        .unwrap_or(0)
}

const TRAIT_TABLES: [(&[u8; 4], u32); 9] = [
    (b"cmap", u32::MAX),
    (b"GSUB", u32::MAX),
    (b"GPOS", u32::MAX),
    (b"OS/2", u32::MAX),
    (b"head", u32::MAX),
    (b"hhea", u32::MAX),
    (b"maxp", u32::MAX),
    (b"fvar", u32::MAX),
    (b"post", POST_HEADER_BYTES),
];
const POST_HEADER_BYTES: u32 = 32;

pub fn traits(path: &Path, index: u32) -> Option<Traits> {
    let data = sfnt::subset(path, index, &TRAIT_TABLES)?;
    let font = FontRef::from_index(&data, 0)?;
    Some(Traits {
        mono: font.metrics(&[]).is_monospace,
        variable: font.variations().count() > 0,
        class: family_class(&font),
        scripts: scripts_of(&font).into_iter().map(str::to_owned).collect(),
    })
}

pub fn info(data: &[u8], index: u32) -> Option<Info> {
    let font = FontRef::from_index(data, usize::try_from(index).ok()?)?;
    let metrics = font.metrics(&[]);
    let mut features: Vec<Feature> = Vec::new();
    for f in font.features() {
        let tag = f.tag().to_be_bytes();
        if !features.iter().any(|x| x.tag == tag) {
            features.push(Feature {
                tag,
                name: f.name().unwrap_or_default().to_owned(),
            });
        }
    }
    features.sort_by_key(|f| f.tag);
    let axes = font
        .variations()
        .map(|v| Axis {
            tag: tag_text(v.tag()),
            name: v
                .name(Some("en"))
                .map(|s| s.chars().collect())
                .unwrap_or_default(),
            min: v.min_value(),
            default: v.default_value(),
            max: v.max_value(),
        })
        .collect();
    Some(Info {
        full_name: text(&font, StringId::Full),
        postscript: text(&font, StringId::PostScript),
        version: text(&font, StringId::Version),
        designer: text(&font, StringId::Designer),
        vendor: text(&font, StringId::Manufacturer),
        license: text(&font, StringId::License),
        license_url: text(&font, StringId::LicenseUrl),
        copyright: text(&font, StringId::Copyright),
        glyphs: metrics.glyph_count,
        mono: metrics.is_monospace,
        scripts: scripts_of(&font),
        features,
        axes,
    })
}

pub fn family_name(path: &Path) -> Option<String> {
    let data = sfnt::subset(path, 0, &[(b"name", u32::MAX)])?;
    let font = FontRef::from_index(&data, 0)?;
    let n = text(&font, StringId::Family);
    if n.is_empty() { None } else { Some(n) }
}

pub fn codepoints(data: &[u8], index: u32) -> Vec<u32> {
    let Some(font) = usize::try_from(index)
        .ok()
        .and_then(|i| FontRef::from_index(data, i))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    font.charmap().enumerate(|cp, _| {
        if char::from_u32(cp).is_some_and(|c| !c.is_control()) {
            out.push(cp);
        }
    });
    out.sort_unstable();
    out.dedup();
    out
}
