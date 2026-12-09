#[cfg(feature = "avif")]
mod avif;
#[cfg(feature = "heif")]
mod heif;
#[cfg(feature = "jxl")]
mod jxl;
#[cfg(feature = "photo")]
mod photo;
mod pixels;
mod png_io;
#[cfg(feature = "raw")]
mod raw;
#[cfg(feature = "icons")]
mod svg;

use std::path::Path;

use anyhow::{Context, Result, bail};

#[cfg(feature = "photo")]
pub use photo::{clear_exif_orientation, exif_fields, exif_orientation, to_srgb};
pub use pixels::{Frame, compose_orient, fit_box, fit_pixels, orient, scale};
pub use png_io::png_text;
#[cfg(feature = "icons")]
pub use svg::rasterize_svg;

pub const SOURCE_MAX_PIXELS: u64 = 1 << 28;
pub const FILE_MAX_BYTES: u64 = 1 << 30;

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
    let groups: [(bool, &'static [&'static str]); 7] = [
        (true, PNG_EXTENSIONS),
        (cfg!(feature = "icons"), SVG_EXTENSIONS),
        (cfg!(feature = "photo"), PHOTO_EXTENSIONS),
        (cfg!(feature = "heif"), HEIF_EXTENSIONS),
        (cfg!(any(feature = "heif", feature = "avif")), AVIF_EXTENSIONS),
        (cfg!(feature = "jxl"), JXL_EXTENSIONS),
        (cfg!(feature = "raw"), RAW_EXTENSIONS),
    ];
    groups
        .into_iter()
        .filter(|(on, _)| *on)
        .flat_map(|(_, list)| list.iter().copied())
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
            #[cfg(feature = "photo")]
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
    #[cfg(feature = "photo")]
    Jpeg,
    #[cfg(feature = "photo")]
    WebP,
    #[cfg(feature = "photo")]
    Gif,
    #[cfg(feature = "photo")]
    Bmp,
    #[cfg(feature = "photo")]
    Tiff,
    #[cfg(feature = "photo")]
    Ico,
    #[cfg(feature = "photo")]
    Tga,
    #[cfg(feature = "photo")]
    Qoi,
    #[cfg(feature = "photo")]
    Pnm,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            #[cfg(feature = "photo")]
            Format::Jpeg => "jpg",
            #[cfg(feature = "photo")]
            Format::WebP => "webp",
            #[cfg(feature = "photo")]
            Format::Gif => "gif",
            #[cfg(feature = "photo")]
            Format::Bmp => "bmp",
            #[cfg(feature = "photo")]
            Format::Tiff => "tiff",
            #[cfg(feature = "photo")]
            Format::Ico => "ico",
            #[cfg(feature = "photo")]
            Format::Tga => "tga",
            #[cfg(feature = "photo")]
            Format::Qoi => "qoi",
            #[cfg(feature = "photo")]
            Format::Pnm => "ppm",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Format> {
        let ext = ext.to_ascii_lowercase();
        Some(match ext.as_str() {
            "png" => Format::Png,
            #[cfg(feature = "photo")]
            "jpg" | "jpeg" => Format::Jpeg,
            #[cfg(feature = "photo")]
            "webp" => Format::WebP,
            #[cfg(feature = "photo")]
            "gif" => Format::Gif,
            #[cfg(feature = "photo")]
            "bmp" => Format::Bmp,
            #[cfg(feature = "photo")]
            "tif" | "tiff" => Format::Tiff,
            #[cfg(feature = "photo")]
            "ico" => Format::Ico,
            #[cfg(feature = "photo")]
            "tga" => Format::Tga,
            #[cfg(feature = "photo")]
            "qoi" => Format::Qoi,
            #[cfg(feature = "photo")]
            "ppm" | "pnm" | "pgm" | "pbm" => Format::Pnm,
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
        #[cfg(feature = "photo")]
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

#[cfg(feature = "icons")]
fn decode_svg(bytes: &[u8], max_pixels: u64) -> Result<Decoded> {
    Ok(Decoded {
        frames: vec![svg::render(bytes, None, max_pixels)?],
        icc: None,
        exif_orientation: 1,
    })
}
#[cfg(not(feature = "icons"))]
fn decode_svg(_: &[u8], _: u64) -> Result<Decoded> {
    bail!("SVG is not built into this binary")
}

#[cfg(feature = "avif")]
fn decode_avif(bytes: &[u8]) -> Result<Decoded> {
    avif::decode(bytes)
}
#[cfg(all(feature = "heif", not(feature = "avif")))]
fn decode_avif(bytes: &[u8]) -> Result<Decoded> {
    heif::decode(bytes)
}
#[cfg(not(any(feature = "avif", feature = "heif")))]
fn decode_avif(_: &[u8]) -> Result<Decoded> {
    bail!("AVIF is not built into this binary")
}

#[cfg(feature = "heif")]
fn decode_heif(bytes: &[u8]) -> Result<Decoded> {
    heif::decode(bytes)
}
#[cfg(not(feature = "heif"))]
fn decode_heif(_: &[u8]) -> Result<Decoded> {
    bail!("HEIF is not built into this binary")
}

#[cfg(feature = "jxl")]
fn decode_jxl(bytes: &[u8]) -> Result<Decoded> {
    jxl::decode(bytes)
}
#[cfg(not(feature = "jxl"))]
fn decode_jxl(_: &[u8]) -> Result<Decoded> {
    bail!("JPEG XL is not built into this binary")
}

#[cfg(feature = "raw")]
fn decode_raw(bytes: &[u8]) -> Result<Decoded> {
    raw::decode(bytes)
}
#[cfg(not(feature = "raw"))]
fn decode_raw(_: &[u8]) -> Result<Decoded> {
    bail!("camera RAW is not built into this binary")
}

#[cfg(feature = "photo")]
fn decode_photo(bytes: &[u8]) -> Result<Decoded> {
    let fmt = photo::guess(bytes).context("unrecognised image format")?;
    photo::decode(bytes, fmt)
}
#[cfg(not(feature = "photo"))]
fn decode_photo(_: &[u8]) -> Result<Decoded> {
    bail!("this image format is not built into this binary")
}

pub fn decode(bytes: &[u8], ext: &str, max_pixels: u64) -> Result<Decoded> {
    let kind = sniff(bytes, ext).context("unrecognised image")?;
    let mut d = match kind {
        Kind::Png => png_io::decode(bytes)?,
        Kind::Svg => decode_svg(bytes, max_pixels)?,
        Kind::Avif => decode_avif(bytes)?,
        Kind::Heif => decode_heif(bytes)?,
        Kind::Jxl => decode_jxl(bytes)?,
        Kind::Raw => decode_raw(bytes)?,
        Kind::Photo => decode_photo(bytes)?,
    };
    for f in &mut d.frames {
        fit_pixels(f, max_pixels);
    }
    Ok(d)
}

pub fn decode_path(path: &Path, max_pixels: u64) -> Result<Decoded> {
    let bytes = rot_sys::fsutil::read_bytes_capped(path, FILE_MAX_BYTES)
        .with_context(|| format!("reading {}", path.display()))?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    decode(&bytes, ext, max_pixels).with_context(|| format!("decoding {}", path.display()))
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
