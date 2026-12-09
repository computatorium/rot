use std::io::{Cursor, Read};

use anyhow::{Context, Result, bail};

use crate::{Decoded, Frame, SOURCE_MAX_PIXELS};

pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded> {
    let mut dec = png::Decoder::new(Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = dec.read_info().context("reading the PNG header")?;
    let (w, h) = (r.info().width, r.info().height);
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > SOURCE_MAX_PIXELS {
        bail!("PNG size {w}x{h} is outside the accepted range");
    }
    let icc = r.info().icc_profile.as_ref().map(|c| c.to_vec());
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
    let frame = Frame::new(info.width, info.height, rgba).context("PNG pixel data")?;
    Ok(Decoded {
        frames: vec![frame],
        icc,
        exif_orientation: 1,
    })
}

pub(crate) fn encode(rgba: &[u8], w: u32, h: u32, text: &[(String, String)]) -> Result<Vec<u8>> {
    if w == 0 || h == 0 || rgba.len() as u64 != u64::from(w) * u64::from(h) * 4 {
        bail!("pixel data does not match {w}x{h}");
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    for (k, v) in text {
        enc.add_text_chunk(k.clone(), v.clone())
            .context("PNG text chunk")?;
    }
    let mut wr = enc.write_header().context("PNG header")?;
    wr.write_image_data(rgba).context("PNG data")?;
    wr.finish().context("PNG end")?;
    Ok(out)
}

pub fn png_text(reader: impl Read + std::io::Seek) -> Result<Vec<(String, String)>> {
    let r = png::Decoder::new(std::io::BufReader::new(reader))
        .read_info()
        .context("reading the PNG header")?;
    Ok(r.info()
        .uncompressed_latin1_text
        .iter()
        .map(|c| (c.keyword.clone(), c.text.clone()))
        .collect())
}
