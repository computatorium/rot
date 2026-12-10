use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use jxl_oxide::{EnumColourEncoding, JxlImage, RenderingIntent};

use crate::{Decoded, Frame, FrameBudget, SOURCE_MAX_PIXELS};

fn err(e: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    anyhow!("{e}")
}

pub(crate) fn decode(bytes: &[u8], max_frames: usize) -> Result<Decoded> {
    let mut image = JxlImage::builder().read(bytes).map_err(err)?;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > SOURCE_MAX_PIXELS {
        bail!("JPEG XL size {w}x{h} is outside the accepted range");
    }
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let tick = image
        .image_header()
        .metadata
        .animation
        .as_ref()
        .map_or(0.0, |a| {
            f64::from(a.tps_denominator) / f64::from(a.tps_numerator.max(1))
        });
    let frame_bytes = usize::try_from(u64::from(w) * u64::from(h) * 4)?;
    let mut budget = FrameBudget::new(max_frames);
    let mut frames = Vec::new();
    for i in 0..image.num_loaded_keyframes() {
        if !budget.admit(frames.len(), frame_bytes) {
            break;
        }
        let render = image.render_frame(i).map_err(err)?;
        let delay = Duration::from_secs_f64(f64::from(render.duration()) * tick);
        let mut stream = render.stream();
        let (fw, fh, ch) = (stream.width(), stream.height(), stream.channels() as usize);
        if (fw, fh) != (w, h) {
            bail!("JPEG XL frame size {fw}x{fh} differs from the image size {w}x{h}");
        }
        let mut buf = vec![0u8; fw as usize * fh as usize * ch];
        stream.write_to_buffer(&mut buf);
        let rgba: Vec<u8> = match ch {
            1 => buf.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
            2 => buf
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            3 => buf
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            4 => buf,
            n => bail!("JPEG XL with {n} channels is not supported"),
        };
        let mut f = Frame::new(fw, fh, rgba).context("JPEG XL pixel data")?;
        f.delay = delay;
        frames.push(f);
    }
    if frames.is_empty() {
        bail!("JPEG XL has no frames");
    }
    Ok(Decoded {
        frames,
        icc: None,
        exif_orientation: 1,
    })
}
