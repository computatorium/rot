use anyhow::{Context, Result, anyhow, bail};
use libheif_rs::{
    Channel, ColorSpace, CompressionFormat, EncoderQuality, HeifContext, Image, LibHeif, RgbChroma,
};

use crate::{Decoded, Format, Frame, SOURCE_MAX_PIXELS};

pub(crate) fn encode(format: Format, rgba: &[u8], w: u32, h: u32, quality: u8) -> Result<Vec<u8>> {
    let row = w as usize * 4;
    if w == 0 || h == 0 || rgba.len() != row * h as usize {
        bail!("pixel data does not match {w}x{h}");
    }
    let compression = match format {
        Format::Avif => CompressionFormat::Av1,
        _ => CompressionFormat::Hevc,
    };
    let mut img = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgba))
        .map_err(|e| anyhow!("HEIF image: {e}"))?;
    img.create_plane(Channel::Interleaved, w, h, 8)
        .map_err(|e| anyhow!("HEIF plane: {e}"))?;
    let plane = img
        .planes_mut()
        .interleaved
        .context("HEIF has no interleaved plane")?;
    for (y, src) in rgba.chunks_exact(row).enumerate() {
        let at = y * plane.stride;
        plane
            .data
            .get_mut(at..at + row)
            .context("HEIF row out of range")?
            .copy_from_slice(src);
    }
    let lib = LibHeif::new();
    let mut enc = lib
        .encoder_for_format(compression)
        .map_err(|e| anyhow!("no {} encoder in libheif: {e}", format.extension()))?;
    enc.set_quality(if quality >= 100 {
        EncoderQuality::LossLess
    } else {
        EncoderQuality::Lossy(quality)
    })
    .map_err(|e| anyhow!("encoder quality: {e}"))?;
    let mut ctx = HeifContext::new().map_err(|e| anyhow!("HEIF context: {e}"))?;
    ctx.encode_image(&img, &mut enc, None)
        .map_err(|e| anyhow!("encoding the {}: {e}", format.extension()))?;
    ctx.write_to_bytes()
        .map_err(|e| anyhow!("writing the {}: {e}", format.extension()))
}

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
