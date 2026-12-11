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
    crate::premultiply(&mut data);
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
    let (cw, ch) = inscribed(w, h, degrees);
    let (cw, ch) = ((cw - 2.0).max(1.0), (ch - 2.0).max(1.0));
    let (x0, y0) = (
        ((nw - cw) / 2.0).floor().max(0.0) as usize,
        ((nh - ch) / 2.0).floor().max(0.0) as usize,
    );
    let (cw, ch) = ((cw.floor() as usize).max(1), (ch.floor() as usize).max(1));
    let (cw, ch) = (cw.min(nw as usize - x0), ch.min(nh as usize - y0));
    let stride = nw as usize * 4;
    let mut rgba = Vec::with_capacity(cw * ch * 4);
    for row in out.data().chunks_exact(stride).skip(y0).take(ch) {
        if let Some(line) = row.get(x0 * 4..(x0 + cw) * 4) {
            rgba.extend_from_slice(line);
        }
    }
    crate::unpremultiply(&mut rgba);
    Frame::new(cw as u32, ch as u32, rgba).context("the rotated pixels do not fit")
}

fn inscribed(w: f32, h: f32, degrees: f32) -> (f32, f32) {
    let (s, c) = degrees.to_radians().sin_cos();
    let (s, c) = (s.abs(), c.abs());
    let (long, short) = (w.max(h), w.min(h));
    if short <= 2.0 * s * c * long || (s - c).abs() < 1e-3 {
        let x = 0.5 * short;
        if w >= h {
            (x / s.max(1e-6), x / c.max(1e-6))
        } else {
            (x / c.max(1e-6), x / s.max(1e-6))
        }
    } else {
        let c2 = c * c - s * s;
        ((w * c - h * s) / c2, (h * c - w * s) / c2)
    }
}
