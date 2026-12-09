//! Images and icons: decoded premultiplied RGBA, PNG and SVG loaders, a
//! bounded cache and the icon resolver an app installs.
//!
//! SVGs are rasterized at the physical size they are shown at (crisp at
//! fractional scales); PNGs are decoded once and scaled when painted
//! ([`crate::Painter::image`]). Named icons are looked up through the
//! resolver the app sets with [`set_icon_resolver`] (Rot's apps pass
//! `rot_desktop::icons::lookup`; rot-ui knows no icon themes itself).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, bail};

/// A decoded image: premultiplied RGBA rows, cheap to clone and share
/// across threads (decode on a worker, paint on the UI thread).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image(Arc<ImageData>);

#[derive(Debug, PartialEq, Eq)]
struct ImageData {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Largest edge accepted from a file (a hostile PNG must not allocate
/// gigabytes).
const MAX_EDGE: u32 = 8192;

impl Image {
    /// From straight (not premultiplied) RGBA pixels.
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Image> {
        if rgba.len() != width as usize * height as usize * 4 {
            bail!("image data does not match {width}×{height}");
        }
        for p in rgba.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * a + 127) / 255) as u8;
            }
        }
        Ok(Image(Arc::new(ImageData {
            width,
            height,
            rgba,
        })))
    }

    /// From premultiplied RGBA pixels (derived images: mips, crops).
    pub(crate) fn from_premultiplied(width: u32, height: u32, rgba: Vec<u8>) -> Option<Image> {
        (width > 0 && height > 0 && rgba.len() == width as usize * height as usize * 4).then(|| {
            Image(Arc::new(ImageData {
                width,
                height,
                rgba,
            }))
        })
    }

    /// Straight (not premultiplied) RGBA rows, as file formats store them
    /// (thumbnails, saved copies).
    pub fn to_straight_rgba(&self) -> Vec<u8> {
        let mut out = self.0.rgba.clone();
        for p in out.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            if a != 0 && a != 255 {
                for c in &mut p[..3] {
                    *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        out
    }

    pub fn width(&self) -> u32 {
        self.0.width
    }

    pub fn height(&self) -> u32 {
        self.0.height
    }

    /// Premultiplied RGBA rows.
    pub fn data(&self) -> &[u8] {
        &self.0.rgba
    }

    /// Decode a PNG (any colour type and bit depth).
    pub fn from_png(bytes: &[u8]) -> Result<Image> {
        let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
        dec.set_transformations(png::Transformations::normalize_to_color8());
        let mut r = dec.read_info().context("reading the PNG header")?;
        let (w, h) = (r.info().width, r.info().height);
        if w == 0 || h == 0 || w > MAX_EDGE || h > MAX_EDGE {
            bail!("PNG size {w}×{h} is outside 1..={MAX_EDGE}");
        }
        let size = r
            .output_buffer_size()
            .context("PNG output size overflows")?;
        let mut buf = vec![0; size];
        let info = r.next_frame(&mut buf).context("decoding the PNG")?;
        buf.truncate(info.buffer_size());
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::GrayscaleAlpha => buf
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Grayscale => buf.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
            png::ColorType::Indexed => bail!("indexed PNG was not expanded"),
        };
        Image::from_rgba(info.width, info.height, rgba)
    }

    /// Rasterize an SVG to fit a `size`×`size` px box (aspect kept).
    pub fn from_svg(bytes: &[u8], size: u32) -> Result<Image> {
        let size = size.clamp(1, MAX_EDGE);
        let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
            .context("parsing the SVG")?;
        let ts = tree.size();
        let k = size as f32 / ts.width().max(ts.height()).max(1e-3);
        let (w, h) = (
            ((ts.width() * k).round() as u32).max(1),
            ((ts.height() * k).round() as u32).max(1),
        );
        let mut pm = tiny_skia::Pixmap::new(w, h).context("allocating the SVG raster")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(k, k),
            &mut pm.as_mut(),
        );
        Ok(Image(Arc::new(ImageData {
            width: w,
            height: h,
            rgba: pm.take(),
        })))
    }

    /// Load a PNG or SVG file; SVGs are rasterized for `size` px.
    pub fn load(path: &Path, size: u32) -> Result<Image> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let svg = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let r = if svg {
            Image::from_svg(&bytes, size)
        } else {
            Image::from_png(&bytes)
        };
        r.with_context(|| format!("loading {}", path.display()))
    }
}

/// Maps an icon name and physical size to a file.
pub type IconResolver = dyn Fn(&str, u32) -> Option<PathBuf> + Send + Sync;

fn resolver() -> &'static Mutex<Option<Box<IconResolver>>> {
    static R: OnceLock<Mutex<Option<Box<IconResolver>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(None))
}

/// Install the process-wide icon lookup (named icons → files). Without
/// one, named icons are absent and widgets show their text instead.
pub fn set_icon_resolver(f: impl Fn(&str, u32) -> Option<PathBuf> + Send + Sync + 'static) {
    if let Ok(mut r) = resolver().lock() {
        *r = Some(Box::new(f));
    }
    if let Ok(mut c) = cache().lock() {
        c.clear();
    }
}

/// Bounded cache of loaded icons and images by (path or name, px).
struct Cache {
    map: HashMap<(String, u32), Option<Image>>,
    order: Vec<(String, u32)>,
}

const CACHE_ENTRIES: usize = 512;

impl Cache {
    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
    fn get_or(&mut self, key: (String, u32), f: impl FnOnce() -> Option<Image>) -> Option<Image> {
        if let Some(v) = self.map.get(&key) {
            return v.clone();
        }
        let v = f();
        if self.order.len() >= CACHE_ENTRIES {
            let old = self.order.remove(0);
            self.map.remove(&old);
        }
        self.order.push(key.clone());
        self.map.insert(key, v.clone());
        v
    }
}

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(Cache {
            map: HashMap::new(),
            order: Vec::new(),
        })
    })
}

/// The icon `name` at `px` physical pixels through the resolver, cached
/// (misses too). A name that is a path (`/…`) is loaded directly.
pub fn icon(name: &str, px: u32) -> Option<Image> {
    let Ok(mut c) = cache().lock() else {
        return None;
    };
    c.get_or((name.to_string(), px), || {
        let path = if name.starts_with('/') {
            Some(PathBuf::from(name))
        } else {
            resolver().lock().ok()?.as_ref()?(name, px)
        }?;
        match Image::load(&path, px) {
            Ok(i) => Some(i),
            Err(e) => {
                eprintln!("rot-ui: icon {name}: {e:#}");
                None
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2×1 RGBA PNG: opaque red, half-transparent blue.
    pub(crate) fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, 2, 1);
            e.set_color(png::ColorType::Rgba);
            e.set_depth(png::BitDepth::Eight);
            let mut w = e.write_header().unwrap();
            w.write_image_data(&[255, 0, 0, 255, 0, 0, 255, 128])
                .unwrap();
        }
        out
    }

    #[test]
    fn png_decodes_premultiplied_and_svg_rasterizes_at_size() {
        let i = Image::from_png(&tiny_png()).unwrap();
        assert_eq!((i.width(), i.height()), (2, 1));
        assert_eq!(&i.data()[..4], &[255, 0, 0, 255]);
        assert_eq!(&i.data()[4..], &[0, 0, 128, 128], "premultiplied");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#00ff00"/></svg>"##;
        let s = Image::from_svg(svg, 24).unwrap();
        assert_eq!((s.width(), s.height()), (24, 12));
        let mid = (6 * 24 + 12) * 4;
        assert_eq!(&s.data()[mid..mid + 4], &[0, 255, 0, 255]);
        assert!(Image::from_png(b"not a png").is_err());
    }

    #[test]
    fn named_icons_go_through_the_resolver_and_are_cached() {
        let dir = std::env::temp_dir().join(format!("rot-ui-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.png");
        std::fs::write(&p, tiny_png()).unwrap();
        let want = p.clone();
        set_icon_resolver(move |name, _| (name == "test-x").then(|| want.clone()));
        assert!(icon("test-x", 16).is_some());
        assert!(icon("test-missing", 16).is_none());
        std::fs::remove_file(&p).unwrap();
        assert!(icon("test-x", 16).is_some(), "cached");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
