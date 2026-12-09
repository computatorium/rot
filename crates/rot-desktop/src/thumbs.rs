//! The freedesktop.org Thumbnail Managing Standard: where a file's cached
//! thumbnail lives, whether it is still valid, and writing one.
//!
//! A thumbnail is `$XDG_CACHE_HOME/thumbnails/<size>/<md5 of the file URI>.png`
//! carrying the text chunks `Thumb::URI` and `Thumb::MTime` of the file it
//! shows; it is stale when either differs. Failures are remembered as empty
//! images under `fail/rot/` so a broken file is not decoded again until it
//! changes. Files are written atomically with mode 0600 in 0700 directories.
//!
//! This module never decodes or scales images: callers (Explorer, Image,
//! Media) render the thumbnail and hand over straight (not premultiplied)
//! RGBA pixels; `lookup` returns the path to load.

use std::fs::File;
use std::io::{self, BufWriter};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rot_core::uri::file_uri;

/// Thumbnail edge classes of the specification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// 128 px.
    Normal,
    /// 256 px.
    Large,
    /// 512 px.
    XLarge,
}

impl Size {
    pub fn dir(self) -> &'static str {
        match self {
            Size::Normal => "normal",
            Size::Large => "large",
            Size::XLarge => "x-large",
        }
    }
    /// Longest edge in pixels.
    pub fn px(self) -> u32 {
        match self {
            Size::Normal => 128,
            Size::Large => 256,
            Size::XLarge => 512,
        }
    }
    /// The smallest class holding `px`.
    pub fn for_px(px: u32) -> Size {
        match px {
            0..=128 => Size::Normal,
            129..=256 => Size::Large,
            _ => Size::XLarge,
        }
    }
}

/// Name of the application directory under `fail/`.
const FAIL_APP: &str = "rot";

fn cache_home() -> Option<PathBuf> {
    rot_sys::fsutil::xdg_cache_home().ok()
}

/// `<cache>/thumbnails`.
pub fn root() -> Option<PathBuf> {
    cache_home().map(|c| c.join("thumbnails"))
}

fn mtime_secs(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// The thumbnail's file name: lowercase hex md5 of the URI.
pub fn name_for(uri: &str) -> String {
    let d = md5(uri.as_bytes());
    let mut s = String::with_capacity(36);
    for b in d {
        s.push_str(&format!("{b:02x}"));
    }
    s.push_str(".png");
    s
}

/// Path where `path`'s thumbnail of class `size` lives under `root`.
pub fn thumb_path(root: &Path, path: &Path, size: Size) -> PathBuf {
    root.join(size.dir()).join(name_for(&file_uri(path)))
}

/// The valid cached thumbnail of `path`, if any.
pub fn lookup(path: &Path, size: Size) -> Option<PathBuf> {
    lookup_in(&root()?, path, size)
}

/// The failure marker of `path`, if it is still valid (the file has not
/// changed since decoding failed).
pub fn failed(path: &Path) -> bool {
    root().is_some_and(|r| failed_in(&r, path))
}

/// Write `path`'s thumbnail: `width`×`height` straight RGBA pixels, at most
/// `size.px()` on the long edge.
pub fn store(path: &Path, size: Size, width: u32, height: u32, rgba: &[u8]) -> io::Result<PathBuf> {
    let root = root().ok_or_else(|| io::Error::other("no cache directory"))?;
    store_in(&root, path, size, width, height, rgba)
}

/// Remember that `path` cannot be thumbnailed.
pub fn fail(path: &Path) -> io::Result<()> {
    let root = root().ok_or_else(|| io::Error::other("no cache directory"))?;
    fail_in(&root, path)
}

fn lookup_in(root: &Path, path: &Path, size: Size) -> Option<PathBuf> {
    let uri = file_uri(path);
    let mtime = mtime_secs(path)?;
    let p = root.join(size.dir()).join(name_for(&uri));
    valid(&p, &uri, mtime).then_some(p)
}

fn failed_in(root: &Path, path: &Path) -> bool {
    let uri = file_uri(path);
    let Some(mtime) = mtime_secs(path) else {
        return false;
    };
    valid(
        &root.join("fail").join(FAIL_APP).join(name_for(&uri)),
        &uri,
        mtime,
    )
}

/// Whether the PNG at `p` carries this URI and modification time.
fn valid(p: &Path, uri: &str, mtime: u64) -> bool {
    let Ok(f) = File::open(p) else {
        return false;
    };
    let Ok(r) = png::Decoder::new(io::BufReader::new(f)).read_info() else {
        return false;
    };
    let info = r.info();
    let get = |k: &str| {
        info.uncompressed_latin1_text
            .iter()
            .find(|c| c.keyword == k)
            .map(|c| c.text.as_str())
    };
    get("Thumb::URI") == Some(uri) && get("Thumb::MTime") == Some(mtime.to_string().as_str())
}

fn private_dirs(p: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)
}

fn write_png(
    dir: &Path,
    name: &str,
    uri: &str,
    mtime: u64,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> io::Result<PathBuf> {
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pixel data does not match the size",
        ));
    }
    private_dirs(dir)?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        let mut enc = png::Encoder::new(BufWriter::new(f), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.add_text_chunk("Thumb::URI".into(), uri.into())
            .map_err(io::Error::other)?;
        enc.add_text_chunk("Thumb::MTime".into(), mtime.to_string())
            .map_err(io::Error::other)?;
        let mut w = enc.write_header().map_err(io::Error::other)?;
        w.write_image_data(rgba).map_err(io::Error::other)?;
        w.finish().map_err(io::Error::other)
    })();
    let dest = dir.join(name);
    match result.and_then(|()| std::fs::rename(&tmp, &dest)) {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn store_in(
    root: &Path,
    path: &Path,
    size: Size,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> io::Result<PathBuf> {
    let mtime = mtime_secs(path).ok_or_else(|| io::Error::other("cannot read the mtime"))?;
    let uri = file_uri(path);
    write_png(
        &root.join(size.dir()),
        &name_for(&uri),
        &uri,
        mtime,
        width,
        height,
        rgba,
    )
}

fn fail_in(root: &Path, path: &Path) -> io::Result<()> {
    let mtime = mtime_secs(path).ok_or_else(|| io::Error::other("cannot read the mtime"))?;
    let uri = file_uri(path);
    write_png(
        &root.join("fail").join(FAIL_APP),
        &name_for(&uri),
        &uri,
        mtime,
        1,
        1,
        &[0, 0, 0, 0],
    )
    .map(|_| ())
}

/// RFC 1321 MD5 (the specification names thumbnails by it; not used for
/// anything security relevant).
fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) = (
        0x6745_2301u32,
        0xefcd_ab89u32,
        0x98ba_dcfeu32,
        0x1032_5476u32,
    );
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_le_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let m: Vec<u32> = chunk
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| u32::from_le_bytes(*w))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for (i, (&ki, &si)) in k.iter().zip(S.iter()).enumerate() {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f2 = f
                .wrapping_add(a)
                .wrapping_add(ki)
                .wrapping_add(m.get(g).copied().unwrap_or(0));
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f2.rotate_left(si));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (dst, v) in out.as_chunks_mut::<4>().0.iter_mut().zip([a0, b0, c0, d0]) {
        *dst = v.to_le_bytes();
    }
    out
}

