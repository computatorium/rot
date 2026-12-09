use std::io::Cursor;

use anyhow::{Context, Result};
use image::codecs::avif::AvifDecoder;
use image::{DynamicImage, ImageDecoder};

use crate::pixels::orient_px;
use crate::{Decoded, Frame, SOURCE_MAX_PIXELS};

fn children(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(head) = data.get(at..at + 8) {
        let (Some(sz), Some(ty)) = (head.first_chunk::<4>(), head.last_chunk::<4>()) else {
            break;
        };
        let size = u32::from_be_bytes(*sz) as usize;
        let ty = *ty;
        let (body, end) = match size {
            0 => (at + 8, data.len()),
            1 => {
                let Some(ext) = data.get(at + 8..at + 16) else {
                    break;
                };
                let n = u64::from_be_bytes(ext.try_into().unwrap_or([0; 8])) as usize;
                (at + 16, at.saturating_add(n))
            }
            n => (at + 8, at.saturating_add(n)),
        };
        let Some(content) = data.get(body..end.min(data.len())) else {
            break;
        };
        out.push((ty, content));
        if end <= at {
            break;
        }
        at = end;
    }
    out
}

fn find<'a>(boxes: &[([u8; 4], &'a [u8])], ty: &[u8; 4]) -> Option<&'a [u8]> {
    boxes.iter().find(|(t, _)| t == ty).map(|(_, b)| *b)
}

pub(crate) fn orientation(bytes: &[u8]) -> u8 {
    let top = children(bytes);
    let Some(meta) = find(&top, b"meta").and_then(|m| m.get(4..)) else {
        return 1;
    };
    let Some(iprp) = find(&children(meta), b"iprp") else {
        return 1;
    };
    let Some(ipco) = find(&children(iprp), b"ipco") else {
        return 1;
    };
    let props = children(ipco);
    let turns = find(&props, b"irot")
        .and_then(|b| b.first())
        .map_or(0, |a| a & 3);
    let mirror = find(&props, b"imir")
        .and_then(|b| b.first())
        .map(|a| a & 1);
    let probe: Vec<u8> = (0..6).collect();
    let (mut data, mut w, mut h) = (probe.clone(), 3u32, 2u32);
    for _ in 0..turns {
        (data, w, h) = orient_px(&data, w, h, 8, 1);
    }
    if let Some(axis) = mirror {
        (data, w, h) = orient_px(&data, w, h, if axis == 0 { 4 } else { 2 }, 1);
    }
    (1..=8u8)
        .find(|o| {
            let (d, dw, dh) = orient_px(&probe, 3, 2, *o, 1);
            (d, dw, dh) == (data.clone(), w, h)
        })
        .unwrap_or(1)
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded> {
    let mut d = AvifDecoder::new(Cursor::new(bytes)).context("reading the AVIF header")?;
    let (w, h) = d.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > SOURCE_MAX_PIXELS {
        anyhow::bail!("AVIF size {w}x{h} is outside the accepted range");
    }
    let icc = d.icc_profile()?;
    let img = DynamicImage::from_decoder(d).context("decoding the AVIF")?;
    let frame = Frame::new(img.width(), img.height(), img.to_rgba8().into_raw())
        .context("AVIF pixel data")?;
    Ok(Decoded {
        frames: vec![frame],
        icc,
        exif_orientation: orientation(bytes),
    })
}
