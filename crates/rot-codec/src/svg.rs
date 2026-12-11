use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result};
use resvg::usvg::fontdb;

use crate::{Frame, SOURCE_MAX_PIXELS};

pub fn rasterize_svg(bytes: &[u8], size: u32) -> Result<Frame> {
    render(bytes, Some(size.clamp(1, 16384)), SOURCE_MAX_PIXELS)
}

fn system_fonts() -> Arc<fontdb::Database> {
    static FONTS: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        })
        .clone()
}

fn has_text(bytes: &[u8]) -> bool {
    bytes.windows(5).any(|w| w == b"<text")
}

pub(crate) fn render(bytes: &[u8], size: Option<u32>, max_pixels: u64) -> Result<Frame> {
    let mut options = resvg::usvg::Options::default();
    if has_text(bytes) {
        options.fontdb = system_fonts();
    }
    let tree = resvg::usvg::Tree::from_data(bytes, &options).context("parsing the SVG")?;
    let ts = tree.size();
    let (tw, th) = (ts.width().max(1e-3), ts.height().max(1e-3));
    let mut k = match size {
        Some(s) => s as f32 / tw.max(th),
        None => 1.0,
    };
    let cap = max_pixels.min(SOURCE_MAX_PIXELS) as f32;
    let area = tw * th * k * k;
    if area > cap {
        k *= (cap / area).sqrt();
    }
    let w = ((tw * k + 0.5) as u32).max(1);
    let h = ((th * k + 0.5) as u32).max(1);
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).context("allocating the SVG raster")?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(k, k),
        &mut pm.as_mut(),
    );
    let mut rgba = pm.take();
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Frame::new(w, h, rgba).context("SVG pixel data")
}
