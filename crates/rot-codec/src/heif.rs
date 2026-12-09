use anyhow::{Context, Result, anyhow, bail};
use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};

use crate::{Decoded, Frame, SOURCE_MAX_PIXELS};

pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded> {
    let mut ctx =
        HeifContext::read_from_bytes(bytes).map_err(|e| anyhow!("reading the HEIF file: {e}"))?;
    ctx.set_max_decoding_threads(1);
    let handle = ctx
        .primary_image_handle()
        .map_err(|e| anyhow!("HEIF primary image: {e}"))?;
    let (w, h) = (handle.width(), handle.height());
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > SOURCE_MAX_PIXELS {
        bail!("HEIF size {w}x{h} is outside the accepted range");
    }
    let icc = handle.color_profile_raw().map(|p| p.data);
    let img = LibHeif::new()
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
        .map_err(|e| anyhow!("decoding the HEIF: {e}"))?;
    let plane = img
        .planes()
        .interleaved
        .context("HEIF has no interleaved plane")?;
    let (pw, ph) = (plane.width as usize, plane.height as usize);
    let mut rgba = Vec::with_capacity(pw * ph * 4);
    for row in 0..ph {
        let start = row * plane.stride;
        let line = plane
            .data
            .get(start..start + pw * 4)
            .context("HEIF row out of range")?;
        rgba.extend_from_slice(line);
    }
    let frame = Frame::new(plane.width, plane.height, rgba).context("HEIF pixel data")?;
    Ok(Decoded {
        frames: vec![frame],
        icc,
        exif_orientation: 1,
    })
}
