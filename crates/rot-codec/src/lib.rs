mod heif;
mod jxl;
mod photo;
mod pixels;
mod png_io;
mod raw;
mod svg;

use std::path::Path;

use anyhow::{Context, Result, bail};

pub use photo::{clear_exif_orientation, exif_fields, exif_orientation, to_srgb};
pub use pixels::{Frame, compose_orient, fit_box, fit_pixels, orient, scale};
pub use png_io::png_text;
pub use svg::rasterize_svg;

pub const SOURCE_MAX_PIXELS: u64 = 1 << 28;
pub const FILE_MAX_BYTES: u64 = 1 << 30;
const ANIMATION_MAX_BYTES: usize = 512 << 20;

pub(crate) struct FrameBudget {
    max_frames: usize,
    bytes: usize,
}

impl FrameBudget {
    pub(crate) fn new(max_frames: usize) -> FrameBudget {
        FrameBudget {
            max_frames,
            bytes: 0,
        }
    }

    pub(crate) fn admit(&mut self, taken: usize, frame_bytes: usize) -> bool {
        if taken >= self.max_frames {
            return false;
        }
        let total = self.bytes.saturating_add(frame_bytes);
        if taken > 0 && total > ANIMATION_MAX_BYTES {
            return false;
        }
        self.bytes = total;
        true
    }
}

const RAW_EXTENSIONS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef",
    "srw", "raw", "rwl", "3fr", "erf", "kdc", "dcr", "mef", "mos", "iiq", "x3f", "gpr",
];

const PNG_EXTENSIONS: &[&str] = &["png", "apng"];
const SVG_EXTENSIONS: &[&str] = &["svg", "svgz"];
const PHOTO_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "webp", "gif", "bmp", "dib", "tif", "tiff", "ico", "tga", "qoi",
    "ppm", "pgm", "pbm", "pnm", "hdr", "exr",
];
const HEIF_EXTENSIONS: &[&str] = &["heic", "heif", "hif"];
const AVIF_EXTENSIONS: &[&str] = &["avif"];
const JXL_EXTENSIONS: &[&str] = &["jxl"];

pub fn extensions() -> impl Iterator<Item = &'static str> {
    [
        PNG_EXTENSIONS,
        SVG_EXTENSIONS,
        PHOTO_EXTENSIONS,
        HEIF_EXTENSIONS,
        AVIF_EXTENSIONS,
        JXL_EXTENSIONS,
        RAW_EXTENSIONS,
    ]
    .into_iter()
    .flat_map(|list| list.iter().copied())
}

pub fn supported_extension(ext: &str) -> bool {
    let ext = ext.to_ascii_lowercase();
    extensions().any(|e| e == ext)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub frames: Vec<Frame>,
    pub icc: Option<Vec<u8>>,
    pub exif_orientation: u8,
}

impl Decoded {
    pub fn normalize(&mut self) {
        for f in &mut self.frames {
            orient(f, self.exif_orientation);
            if let Some(icc) = &self.icc {
                let _ = to_srgb(f, icc);
            }
        }
        self.exif_orientation = 1;
        self.icc = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    WebP,
    Gif,
    Bmp,
    Tiff,
    Ico,
    Tga,
    Qoi,
    Pnm,
    Avif,
    Heic,
}

impl Format {
    pub const ALL: [Format; 12] = [
        Format::Png,
        Format::Jpeg,
        Format::WebP,
        Format::Avif,
        Format::Heic,
        Format::Qoi,
        Format::Tiff,
        Format::Bmp,
        Format::Tga,
        Format::Pnm,
        Format::Gif,
        Format::Ico,
    ];

    pub fn lossy(self) -> bool {
        matches!(self, Format::Jpeg | Format::Avif | Format::Heic)
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Png => "image/png",
            Format::Jpeg => "image/jpeg",
            Format::WebP => "image/webp",
            Format::Gif => "image/gif",
            Format::Bmp => "image/bmp",
            Format::Tiff => "image/tiff",
            Format::Ico => "image/vnd.microsoft.icon",
            Format::Tga => "image/x-tga",
            Format::Qoi => "image/qoi",
            Format::Pnm => "image/x-portable-pixmap",
            Format::Avif => "image/avif",
            Format::Heic => "image/heic",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::WebP => "webp",
            Format::Gif => "gif",
            Format::Bmp => "bmp",
            Format::Tiff => "tiff",
            Format::Ico => "ico",
            Format::Tga => "tga",
            Format::Qoi => "qoi",
            Format::Pnm => "ppm",
            Format::Avif => "avif",
            Format::Heic => "heic",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Format> {
        let ext = ext.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" => Format::Png,
            "jpg" | "jpeg" => Format::Jpeg,
            "webp" => Format::WebP,
            "gif" => Format::Gif,
            "bmp" => Format::Bmp,
            "tif" | "tiff" => Format::Tiff,
            "ico" => Format::Ico,
            "tga" => Format::Tga,
            "qoi" => Format::Qoi,
            "ppm" | "pnm" | "pgm" | "pbm" => Format::Pnm,
            "avif" => Format::Avif,
            "heic" | "heif" => Format::Heic,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct EncodeOptions {
    pub quality: u8,
    pub text: Vec<(String, String)>,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        EncodeOptions {
            quality: 90,
            text: Vec::new(),
        }
    }
}

pub fn encode(
    format: Format,
    rgba: &[u8],
    w: u32,
    h: u32,
    opts: &EncodeOptions,
) -> Result<Vec<u8>> {
    match format {
        Format::Png => png_io::encode(rgba, w, h, &opts.text),
        Format::Avif | Format::Heic => heif::encode(format, rgba, w, h, opts.quality),
        other => photo::encode(other, rgba, w, h, opts),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Png,
    Svg,
    Avif,
    Heif,
    Jxl,
    Raw,
    Photo,
}

fn brand(bytes: &[u8]) -> Option<&[u8]> {
    (bytes.get(4..8) == Some(b"ftyp"))
        .then(|| bytes.get(8..12))
        .flatten()
}

fn sniff(bytes: &[u8], ext: &str) -> Option<Kind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Kind::Png);
    }
    if bytes.starts_with(&[0xff, 0x0a]) || bytes.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
        return Some(Kind::Jxl);
    }
    if let Some(b) = brand(bytes) {
        return Some(match b {
            b"avif" | b"avis" => Kind::Avif,
            b"crx " => Kind::Raw,
            _ => Kind::Heif,
        });
    }
    let ext = ext.to_ascii_lowercase();
    if RAW_EXTENSIONS.contains(&ext.as_str()) {
        return Some(Kind::Raw);
    }
    let head = bytes.get(..bytes.len().min(512)).unwrap_or(&[]);
    let text = String::from_utf8_lossy(head);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if ext == "svg"
        || ext == "svgz"
        || trimmed.starts_with("<svg")
        || (trimmed.starts_with("<?xml") && text.contains("<svg"))
    {
        return Some(Kind::Svg);
    }
    Some(Kind::Photo)
}

fn decode_svg(bytes: &[u8], max_pixels: u64) -> Result<Decoded> {
    Ok(Decoded {
        frames: vec![svg::render(bytes, None, max_pixels)?],
        icc: None,
        exif_orientation: 1,
    })
}

fn decode_raw(bytes: &[u8]) -> Result<Decoded> {
    raw::decode(bytes)
}

fn decode_photo(bytes: &[u8], max_frames: usize) -> Result<Decoded> {
    let fmt = photo::guess(bytes).context("unrecognised image format")?;
    photo::decode(bytes, fmt, max_frames)
}

pub fn decode(bytes: &[u8], ext: &str, max_pixels: u64) -> Result<Decoded> {
    decode_frames(bytes, ext, max_pixels, usize::MAX)
}

pub fn decode_still(bytes: &[u8], ext: &str, max_pixels: u64) -> Result<Decoded> {
    decode_frames(bytes, ext, max_pixels, 1)
}

fn decode_frames(bytes: &[u8], ext: &str, max_pixels: u64, max_frames: usize) -> Result<Decoded> {
    let kind = sniff(bytes, ext).context("unrecognised image")?;
    let mut d = match kind {
        Kind::Png => png_io::decode(bytes)?,
        Kind::Svg => decode_svg(bytes, max_pixels)?,
        Kind::Avif => heif::decode(bytes)?,
        Kind::Heif => heif::decode(bytes)?,
        Kind::Jxl => jxl::decode(bytes, max_frames)?,
        Kind::Raw => decode_raw(bytes)?,
        Kind::Photo => decode_photo(bytes, max_frames)?,
    };
    for f in &mut d.frames {
        fit_pixels(f, max_pixels);
    }
    Ok(d)
}

pub fn decode_path(path: &Path, max_pixels: u64) -> Result<Decoded> {
    let bytes = read_source(path)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    decode(&bytes, ext, max_pixels).with_context(|| format!("decoding {}", path.display()))
}

pub fn decode_path_still(path: &Path, max_pixels: u64) -> Result<Decoded> {
    let bytes = read_source(path)?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    decode_still(&bytes, ext, max_pixels).with_context(|| format!("decoding {}", path.display()))
}

fn read_source(path: &Path) -> Result<Vec<u8>> {
    rot_sys::fsutil::read_bytes_capped(path, FILE_MAX_BYTES)
        .with_context(|| format!("reading {}", path.display()))
}

pub fn thumbnail(path: &Path, size: u32) -> Result<Frame> {
    let mut d = decode_path(path, SOURCE_MAX_PIXELS)?;
    if d.frames.is_empty() {
        bail!("{} has no frames", path.display());
    }
    d.frames.truncate(1);
    d.normalize();
    let f = d.frames.swap_remove(0);
    let mut out = fit_box(&f, size);
    out.delay = std::time::Duration::ZERO;
    Ok(out)
}
