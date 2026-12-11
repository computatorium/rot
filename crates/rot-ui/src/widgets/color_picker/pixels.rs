use super::*;

pub(crate) fn paint_checker(cx: &mut PaintCx<'_, '_>, r: PxRect, cell: i32) {
    let c = &cx.theme.tokens.colors;
    let (a, b) = (c.sunken, c.raised);
    let cell = cell.max(1);
    let clip = cx.painter.clip();
    cx.painter.set_clip(clip.intersect(&r));
    let mut y = r.y0;
    let mut row = 0;
    while y < r.y1 {
        let mut x = r.x0;
        let mut col = row;
        while x < r.x1 {
            let sq = PxRect::new(x, y, (x + cell).min(r.x1), (y + cell).min(r.y1));
            cx.painter.fill(sq, if col % 2 == 0 { a } else { b });
            x += cell;
            col += 1;
        }
        y += cell;
        row += 1;
    }
    cx.painter.set_clip(clip);
}

pub(crate) fn paint_swatch(cx: &mut PaintCx<'_, '_>, r: PxRect, c: Rgba) {
    let look = cx.look(&cx.theme.input);
    let lw = cx.line(1.0);
    let inner = r.inset(lw);
    if c.a < 255 {
        let cell = cx.line(cx.theme.metrics.xs * 2.0);
        paint_checker(cx, inner, cell);
    }
    cx.painter.fill(inner, c);
    cx.painter.frame(r, lw, look.border);
}

#[derive(Default)]
pub(super) struct Pictures {
    plane: Option<((i32, i32, u32), Image)>,
    hue: Option<((i32, i32), Image)>,
    alpha: Option<((i32, i32, u32), Image)>,
}

pub fn plane_pixels(w: i32, h: i32, hue: f64) -> Vec<u8> {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let v = 1.0 - y as f64 / (h - 1).max(1) as f64;
        for x in 0..w {
            let s = x as f64 / (w - 1).max(1) as f64;
            let c = Rgba::from_hsv(Hsv { h: hue, s, v });
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

pub fn hue_pixels(w: i32, h: i32) -> Vec<u8> {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let c = Rgba::from_hsv(Hsv {
            h: 360.0 * y as f64 / h as f64,
            s: 1.0,
            v: 1.0,
        });
        for _ in 0..w {
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

pub fn alpha_pixels(w: i32, h: i32, c: Rgba) -> Vec<u8> {
    let (w, h) = (w.max(1) as usize, h.max(1) as usize);
    let mut out = Vec::with_capacity(w * h * 4);
    for _ in 0..h {
        for x in 0..w {
            let a = crate::geom::px(255.0 * x as f64 / (w - 1).max(1) as f64, 1.0) as u8;
            out.extend_from_slice(&[c.r, c.g, c.b, a]);
        }
    }
    out
}

impl Pictures {
    pub(super) fn plane(&mut self, w: i32, h: i32, hue: f64) -> Option<&Image> {
        let key = (w, h, crate::geom::px(hue * 4.0, 1.0) as u32);
        if self.plane.as_ref().is_none_or(|(k, _)| *k != key) {
            let img = Image::from_rgba(
                w as u32,
                h as u32,
                plane_pixels(w, h, f64::from(key.2) / 4.0),
            )
            .ok()?;
            self.plane = Some((key, img));
        }
        self.plane.as_ref().map(|(_, i)| i)
    }

    pub(super) fn hue(&mut self, w: i32, h: i32) -> Option<&Image> {
        let key = (w, h);
        if self.hue.as_ref().is_none_or(|(k, _)| *k != key) {
            let img = Image::from_rgba(w as u32, h as u32, hue_pixels(w, h)).ok()?;
            self.hue = Some((key, img));
        }
        self.hue.as_ref().map(|(_, i)| i)
    }

    pub(super) fn alpha(&mut self, w: i32, h: i32, c: Rgba) -> Option<&Image> {
        let key = (w, h, u32::from_be_bytes([0, c.r, c.g, c.b]));
        if self.alpha.as_ref().is_none_or(|(k, _)| *k != key) {
            let img = Image::from_rgba(w as u32, h as u32, alpha_pixels(w, h, c)).ok()?;
            self.alpha = Some((key, img));
        }
        self.alpha.as_ref().map(|(_, i)| i)
    }
}
