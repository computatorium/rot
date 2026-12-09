use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rot_ui::Image;

const MIN_DELAY: Duration = Duration::from_millis(20);
const DEFAULT_DELAY: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub struct Loaded {
    pub images: Vec<Image>,
    pub delays: Vec<Duration>,
    pub width: u32,
    pub height: u32,
    pub original: (u32, u32),
    pub exif: Vec<(String, String)>,
}

impl Loaded {
    pub fn cost(&self) -> usize {
        self.images
            .iter()
            .map(|i| i.data().len())
            .sum::<usize>()
            .saturating_add(self.exif.len() * 128)
            .saturating_add(256)
    }

    pub fn animated(&self) -> bool {
        self.images.len() > 1
    }

    pub fn reduced(&self) -> bool {
        self.original != (self.width, self.height)
    }
}

pub fn load(path: &Path, max_pixels: u64) -> Result<Loaded> {
    let bytes = rot_sys::fsutil::read_bytes_capped(path, rot_codec::FILE_MAX_BYTES)
        .with_context(|| format!("reading {}", path.display()))?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut d = rot_codec::decode(&bytes, ext, rot_codec::SOURCE_MAX_PIXELS)?;
    let Some(first) = d.frames.first() else {
        bail!("the file has no image data");
    };
    let swap = d.exif_orientation >= 5;
    let source = if swap {
        (first.h, first.w)
    } else {
        (first.w, first.h)
    };
    for f in &mut d.frames {
        rot_codec::fit_pixels(f, max_pixels);
    }
    d.normalize();
    let exif = rot_codec::exif_fields(&bytes);
    let mut images = Vec::with_capacity(d.frames.len());
    let mut delays = Vec::with_capacity(d.frames.len());
    let mut size = (0, 0);
    for f in d.frames {
        size = (f.w, f.h);
        delays.push(match f.delay {
            z if z.is_zero() => DEFAULT_DELAY,
            s if s < MIN_DELAY => DEFAULT_DELAY,
            s => s,
        });
        images.push(Image::from_rgba(f.w, f.h, f.rgba)?);
    }
    Ok(Loaded {
        images,
        delays,
        width: size.0,
        height: size.1,
        original: source,
        exif,
    })
}
