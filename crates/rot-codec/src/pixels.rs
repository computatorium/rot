use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub rgba: Vec<u8>,
    pub w: u32,
    pub h: u32,
    pub delay: Duration,
}

impl Frame {
    pub fn new(w: u32, h: u32, rgba: Vec<u8>) -> Option<Frame> {
        (w > 0 && h > 0 && rgba.len() as u64 == u64::from(w) * u64::from(h) * 4).then_some(Frame {
            rgba,
            w,
            h,
            delay: Duration::ZERO,
        })
    }
}

fn map_xy(o: u8, x: u32, y: u32, w: u32, h: u32) -> (u32, u32) {
    match o {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (h - 1 - y, x),
        7 => (h - 1 - y, w - 1 - x),
        8 => (y, w - 1 - x),
        _ => (x, y),
    }
}

pub(crate) fn orient_px<T: Copy + Default>(
    data: &[T],
    w: u32,
    h: u32,
    o: u8,
    stride: usize,
) -> (Vec<T>, u32, u32) {
    if !(2..=8).contains(&o) {
        return (data.to_vec(), w, h);
    }
    let (nw, nh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![T::default(); data.len()];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = map_xy(o, x, y, w, h);
            let s = (y as usize * w as usize + x as usize) * stride;
            let d = (dy as usize * nw as usize + dx as usize) * stride;
            if let (Some(src), Some(dst)) = (data.get(s..s + stride), out.get_mut(d..d + stride)) {
                dst.copy_from_slice(src);
            }
        }
    }
    (out, nw, nh)
}

pub fn orient(frame: &mut Frame, o: u8) {
    let (rgba, w, h) = orient_px(&frame.rgba, frame.w, frame.h, o, 4);
    frame.rgba = rgba;
    frame.w = w;
    frame.h = h;
}

pub fn scale(frame: &Frame, nw: u32, nh: u32) -> Frame {
    let (nw, nh) = (nw.max(1), nh.max(1));
    if (nw, nh) == (frame.w, frame.h) {
        return frame.clone();
    }
    let (w, h) = (u64::from(frame.w), u64::from(frame.h));
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for dy in 0..u64::from(nh) {
        let y0 = dy * h / u64::from(nh);
        let y1 = ((dy + 1) * h / u64::from(nh)).max(y0 + 1).min(h);
        for dx in 0..u64::from(nw) {
            let x0 = dx * w / u64::from(nw);
            let x1 = ((dx + 1) * w / u64::from(nw)).max(x0 + 1).min(w);
            let (mut r, mut g, mut b, mut a, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for y in y0..y1 {
                let row = (y * w + x0) as usize * 4;
                let end = (y * w + x1) as usize * 4;
                for p in frame.rgba.get(row..end).unwrap_or(&[]).as_chunks::<4>().0 {
                    let pa = u64::from(p[3]);
                    r += u64::from(p[0]) * pa;
                    g += u64::from(p[1]) * pa;
                    b += u64::from(p[2]) * pa;
                    a += pa;
                    n += 1;
                }
            }
            if a == 0 || n == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let half = a / 2;
                out.extend_from_slice(&[
                    ((r + half) / a) as u8,
                    ((g + half) / a) as u8,
                    ((b + half) / a) as u8,
                    ((a + n / 2) / n) as u8,
                ]);
            }
        }
    }
    Frame {
        rgba: out,
        w: nw,
        h: nh,
        delay: frame.delay,
    }
}

pub fn fit_pixels(frame: &mut Frame, max_pixels: u64) {
    let px = u64::from(frame.w) * u64::from(frame.h);
    if max_pixels == 0 || px <= max_pixels {
        return;
    }
    let k = (max_pixels as f64 / px as f64).sqrt();
    let nw = ((f64::from(frame.w) * k) as u32).max(1);
    let nh = ((f64::from(frame.h) * k) as u32).max(1);
    *frame = scale(frame, nw, nh);
}

pub fn fit_box(frame: &Frame, size: u32) -> Frame {
    let long = frame.w.max(frame.h);
    if long <= size || size == 0 {
        return frame.clone();
    }
    let k = f64::from(size) / f64::from(long);
    scale(
        frame,
        ((f64::from(frame.w) * k) as u32).max(1),
        ((f64::from(frame.h) * k) as u32).max(1),
    )
}
