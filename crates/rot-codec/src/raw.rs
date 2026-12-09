use anyhow::{Context, Result, anyhow, bail};
use flashraw::{DecodeOptions, FlashRaw, Limits, OutputFormat};

use crate::{Decoded, Frame, SOURCE_MAX_PIXELS};

pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded> {
    let limits = Limits::default().with_max_output_pixels(SOURCE_MAX_PIXELS);
    let raw =
        FlashRaw::open_with(bytes, limits).map_err(|e| anyhow!("reading the RAW file: {e}"))?;
    let mut opts = DecodeOptions::new(OutputFormat::Rgba8);
    opts.threads = Some(1);
    let frame = raw
        .decode(opts)
        .map_err(|e| anyhow!("decoding the RAW file: {e}"))?;
    let Some(data) = frame.data.as_u8() else {
        bail!("RAW decode did not produce 8-bit pixels");
    };
    let f = Frame::new(frame.width, frame.height, data.to_vec()).context("RAW pixel data")?;
    Ok(Decoded {
        frames: vec![f],
        icc: None,
        exif_orientation: 1,
    })
}
