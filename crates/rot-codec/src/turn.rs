use anyhow::{Context, Result, bail};
use resvg::tiny_skia::{FilterQuality, IntSize, Pixmap, PixmapPaint, Transform};

use crate::{Frame, SOURCE_MAX_PIXELS};

pub fn rotate_by(frame: &Frame, degrees: f32) -> Result<Frame> {
    let (w, h) = (frame.w as f32, frame.h as f32);
    let (s, c) = degrees.to_radians().sin_cos();
    let nw = (w * c.abs() + h * s.abs()).ceil().max(1.0);
    let nh = (w * s.abs() + h * c.abs()).ceil().max(1.0);
    if (nw as u64) * (nh as u64) > SOURCE_MAX_PIXELS {
        bail!("the rotated picture would be too large");
    }
    let mut data = frame.rgba.clone();
    for p in data.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        for v in &mut p[..3] {
            *v = ((u32::from(*v) * a + 127) / 255) as u8;
        }
    }
    let size = IntSize::from_wh(frame.w, frame.h).context("the picture has no size")?;
    let src = Pixmap::from_vec(data, size).context("preparing the picture")?;
    let mut out = Pixmap::new(nw as u32, nh as u32).context("allocating the rotated picture")?;
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..PixmapPaint::default()
    };
    let at = Transform::from_translate(nw / 2.0, nh / 2.0)
        .pre_rotate(degrees)
        .pre_translate(-w / 2.0, -h / 2.0);
    out.draw_pixmap(0, 0, src.as_ref(), &paint, at, None);
    let mut rgba = out.take();
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for v in &mut p[..3] {
                *v = ((u32::from(*v) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Frame::new(nw as u32, nh as u32, rgba).context("the rotated pixels do not fit")
}
