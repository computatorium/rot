use rot_sys::v4l2::{Mode, Pixel};

use crate::filters::{Raster, par_rows};

const MAX_PIXELS: u64 = 1 << 26;

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("a picture from the camera was cut short")]
    Short,
    #[error("a picture from the camera could not be read: {0}")]
    Jpeg(String),
}

pub struct Raw {
    pub bytes: Vec<u8>,
    pub mode: Mode,
    pub stride: usize,
    pub full_range: bool,
}

fn clamp(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn rgb(y: i32, u: i32, v: i32, full: bool) -> [u8; 4] {
    let (d, e) = (u - 128, v - 128);
    if full {
        let c = 256 * y + 128;
        return [
            clamp((c + 359 * e) >> 8),
            clamp((c - 88 * d - 183 * e) >> 8),
            clamp((c + 454 * d) >> 8),
            255,
        ];
    }
    let c = 298 * (y - 16) + 128;
    [
        clamp((c + 409 * e) >> 8),
        clamp((c - 100 * d - 208 * e) >> 8),
        clamp((c + 516 * d) >> 8),
        255,
    ]
}

pub fn rgba(raw: &Raw) -> Result<Raster, DecodeError> {
    let (w, h) = (raw.mode.width as usize, raw.mode.height as usize);
    match raw.mode.pixel {
        Pixel::Mjpeg => {
            let decoded = rot_codec::decode_still(&raw.bytes, "jpg", MAX_PIXELS)
                .map_err(|e| DecodeError::Jpeg(format!("{e:#}")))?;
            let frame = decoded
                .frames
                .into_iter()
                .next()
                .ok_or(DecodeError::Short)?;
            Raster::new(frame.w as usize, frame.h as usize, frame.rgba).ok_or(DecodeError::Short)
        }
        Pixel::Yuyv => {
            let stride = raw.stride.max(w * 2);
            if raw.bytes.len() < stride * h {
                return Err(DecodeError::Short);
            }
            let mut px = vec![255u8; w * h * 4];
            par_rows(&mut px, w * 4, |y, row| {
                let line = raw.bytes.get(y * stride..y * stride + w * 2).unwrap_or(&[]);
                for (pair, out) in line
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(row.as_chunks_mut::<8>().0.iter_mut())
                {
                    let (y0, u, y1, v) = (
                        i32::from(pair[0]),
                        i32::from(pair[1]),
                        i32::from(pair[2]),
                        i32::from(pair[3]),
                    );
                    let (a, b) = (rgb(y0, u, v, raw.full_range), rgb(y1, u, v, raw.full_range));
                    out[..4].copy_from_slice(&a);
                    out[4..].copy_from_slice(&b);
                }
            });
            Raster::new(w, h, px).ok_or(DecodeError::Short)
        }
        Pixel::Nv12 => {
            let stride = raw.stride.max(w);
            let chroma = stride * h;
            if raw.bytes.len() < chroma + stride * h.div_ceil(2) {
                return Err(DecodeError::Short);
            }
            let mut px = vec![255u8; w * h * 4];
            par_rows(&mut px, w * 4, |y, row| {
                let luma = raw.bytes.get(y * stride..y * stride + w).unwrap_or(&[]);
                let uv_at = chroma + (y / 2) * stride;
                let uv = raw.bytes.get(uv_at..uv_at + w).unwrap_or(&[]);
                for (x, (out, l)) in row.as_chunks_mut::<4>().0.iter_mut().zip(luma).enumerate() {
                    let pair = uv.get(x / 2 * 2..x / 2 * 2 + 2).unwrap_or(&[128, 128]);
                    let (u, v) = (
                        i32::from(pair.first().copied().unwrap_or(128)),
                        i32::from(pair.get(1).copied().unwrap_or(128)),
                    );
                    *out = rgb(i32::from(*l), u, v, raw.full_range);
                }
            });
            Raster::new(w, h, px).ok_or(DecodeError::Short)
        }
    }
}
