use rot_text::{Canvas, PixelOrder, TextLayout, TextSystem, mul255};
use rot_theme::Rgba;

use crate::geom::PxRect;

pub struct Painter<'a> {
    pub(crate) canvas: Canvas<'a>,
    scratch: Option<tiny_skia::Pixmap>,
}

impl<'a> Painter<'a> {
    pub fn new(data: &'a mut [u8], width: u32, height: u32, order: PixelOrder) -> Painter<'a> {
        Painter {
            canvas: Canvas::new(data, width, height, order),
            scratch: None,
        }
    }

    pub fn width(&self) -> u32 {
        self.canvas.width
    }

    pub fn height(&self) -> u32 {
        self.canvas.height
    }

    pub fn clip(&self) -> PxRect {
        let c = self.canvas.clip;
        PxRect::new(c.0, c.1, c.2, c.3)
    }

    pub fn set_clip(&mut self, r: PxRect) {
        let r = r.intersect(&PxRect::new(
            0,
            0,
            self.canvas.width as i32,
            self.canvas.height as i32,
        ));
        self.canvas.clip = (r.x0, r.y0, r.x1.max(r.x0), r.y1.max(r.y0));
    }

    fn swz(&self, c: Rgba) -> [u32; 4] {
        let a = u32::from(c.a);
        let (r, g, b) = (
            mul255(u32::from(c.r), a),
            mul255(u32::from(c.g), a),
            mul255(u32::from(c.b), a),
        );
        match self.canvas.order {
            PixelOrder::Rgba => [r, g, b, a],
            PixelOrder::Bgra => [b, g, r, a],
        }
    }

    fn rows(&mut self, r: PxRect) -> impl Iterator<Item = &mut [u8]> {
        let stride = self.canvas.width as usize * 4;
        let (x0, x1) = (r.x0.max(0) as usize * 4, r.x1.max(0) as usize * 4);
        self.canvas
            .data
            .chunks_exact_mut(stride.max(4))
            .skip(r.y0.max(0) as usize)
            .take(r.h().max(0) as usize)
            .filter_map(move |row| row.get_mut(x0..x1))
    }

    pub fn fill(&mut self, r: PxRect, c: Rgba) {
        let r = r.intersect(&self.clip());
        if r.is_empty() || c.a == 0 {
            return;
        }
        let s = self.swz(c).map(|v| v as u8);
        if c.a == 255 {
            let px = [s[0], s[1], s[2], 255];
            for row in self.rows(r) {
                for p in row.as_chunks_mut::<4>().0 {
                    *p = px;
                }
            }
        } else {
            let inv = 255 - u32::from(s[3]);
            for row in self.rows(r) {
                for p in row.as_chunks_mut::<4>().0 {
                    for (d, src) in p.iter_mut().zip(s) {
                        *d = (u32::from(src) + mul255(u32::from(*d), inv)) as u8;
                    }
                }
            }
        }
    }

    pub fn clear(&mut self, r: PxRect) {
        let r = r.intersect(&self.clip());
        if r.is_empty() {
            return;
        }
        for row in self.rows(r) {
            row.fill(0);
        }
    }

    pub fn frame(&mut self, r: PxRect, w: i32, c: Rgba) {
        if r.is_empty() || w <= 0 {
            return;
        }
        let w = w.min(r.w() / 2 + 1).min(r.h() / 2 + 1);
        self.fill(PxRect::new(r.x0, r.y0, r.x1, r.y0 + w), c);
        self.fill(PxRect::new(r.x0, r.y1 - w, r.x1, r.y1), c);
        self.fill(PxRect::new(r.x0, r.y0 + w, r.x0 + w, r.y1 - w), c);
        self.fill(PxRect::new(r.x1 - w, r.y0 + w, r.x1, r.y1 - w), c);
    }

    pub fn bevel(&mut self, r: PxRect, w: i32, raised: bool, light: Rgba, dark: Rgba) {
        if r.is_empty() || w <= 0 {
            return;
        }
        let (tl, br) = if raised { (light, dark) } else { (dark, light) };
        self.fill(PxRect::new(r.x0, r.y0, r.x1 - w, r.y0 + w), tl);
        self.fill(PxRect::new(r.x0, r.y0 + w, r.x0 + w, r.y1 - w), tl);
        self.fill(PxRect::new(r.x0, r.y1 - w, r.x1, r.y1), br);
        self.fill(PxRect::new(r.x1 - w, r.y0, r.x1, r.y1 - w), br);
    }

    pub fn text(&mut self, ts: &mut TextSystem, l: &TextLayout, x: f32, y: f32, c: Rgba) {
        ts.draw(l, &mut self.canvas, (x, y), c);
    }

    pub fn path(&mut self, area: PxRect, path: &tiny_skia::Path, c: Rgba, stroke: Option<f32>) {
        let vis = area.intersect(&self.clip());
        if vis.is_empty() {
            return;
        }
        let (w, h) = (area.w() as u32, area.h() as u32);
        let reuse = matches!(&self.scratch, Some(p) if p.width() >= w && p.height() >= h);
        if !reuse {
            self.scratch = tiny_skia::Pixmap::new(w.max(1), h.max(1));
        }
        let Some(sp) = self.scratch.as_mut() else {
            return;
        };
        raster(sp, path, c, stroke);
        let sw = sp.width() as usize;

        let Some(sp) = self.scratch.take() else {
            return;
        };
        self.composite(area, vis, sp.data(), sw, None);
        self.scratch = Some(sp);
    }

    pub fn overlay(&mut self, area: PxRect, premultiplied: &[u8]) {
        let vis = area.intersect(&self.clip());
        if !vis.is_empty() {
            self.composite(area, vis, premultiplied, area.w().max(0) as usize, None);
        }
    }

    pub fn multiply(&mut self, r: PxRect, c: Rgba) {
        let r = r.intersect(&self.clip());
        if r.is_empty() {
            return;
        }
        let a = u32::from(c.a);
        let tint = match self.canvas.order {
            PixelOrder::Rgba => [c.r, c.g, c.b],
            PixelOrder::Bgra => [c.b, c.g, c.r],
        };
        for row in self.rows(r) {
            for p in row.as_chunks_mut::<4>().0 {
                for (d, t) in p.iter_mut().zip(tint) {
                    let v = u32::from(*d);
                    *d = (mul255(v, 255 - a) + mul255(mul255(v, u32::from(t)), a)) as u8;
                }
            }
        }
    }

    pub fn image(&mut self, img: &crate::Image, dest: PxRect, tint: Option<Rgba>) {
        debug_assert!(
            (dest.w(), dest.h()) == (img.width() as i32, img.height() as i32),
            "Painter::image needs an exact-size destination (use PaintCx::scaled)"
        );
        if (dest.w(), dest.h()) != (img.width() as i32, img.height() as i32) {
            self.image_nearest(img, dest, tint);
            return;
        }
        let vis = dest.intersect(&self.clip());
        if !vis.is_empty() {
            self.composite(dest, vis, img.data(), img.width() as usize, tint);
        }
    }

    pub fn image_nearest(&mut self, img: &crate::Image, dest: PxRect, tint: Option<Rgba>) {
        let vis = dest.intersect(&self.clip());
        let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
        let (dw, dh) = (i64::from(dest.w()), i64::from(dest.h()));
        if vis.is_empty() || iw == 0 || ih == 0 || dw <= 0 || dh <= 0 {
            return;
        }
        let src = img.data();
        for y in vis.y0..vis.y1 {
            let sy = ((i64::from(y - dest.y0) * 2 + 1) * ih / (2 * dh)).min(ih - 1);
            for x in vis.x0..vis.x1 {
                let sx = ((i64::from(x - dest.x0) * 2 + 1) * iw / (2 * dw)).min(iw - 1);
                let si = ((sy * iw + sx) * 4) as usize;
                if let Some(px) = src
                    .get(si..si + 4)
                    .and_then(|p| <[u8; 4]>::try_from(p).ok())
                {
                    self.put(x, y, px, tint);
                }
            }
        }
    }

    fn composite(&mut self, area: PxRect, vis: PxRect, src: &[u8], sw: usize, tint: Option<Rgba>) {
        let bgra = self.canvas.order == PixelOrder::Bgra;
        let stride = self.canvas.width as usize * 4;
        let n = vis.w() as usize * 4;
        for y in vis.y0..vis.y1 {
            let si = ((y - area.y0) as usize * sw + (vis.x0 - area.x0) as usize) * 4;
            let di = y as usize * stride + vis.x0 as usize * 4;
            let (Some(d), Some(s)) = (self.canvas.data.get_mut(di..di + n), src.get(si..si + n))
            else {
                continue;
            };
            for (d, s) in d
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(s.as_chunks::<4>().0)
            {
                over(d, *s, tint, bgra);
            }
        }
    }

    fn put(&mut self, x: i32, y: i32, s: [u8; 4], tint: Option<Rgba>) {
        let bgra = self.canvas.order == PixelOrder::Bgra;
        let di = y as usize * self.canvas.width as usize * 4 + x as usize * 4;
        if let Some(d) = self
            .canvas
            .data
            .get_mut(di..di + 4)
            .and_then(|d| <&mut [u8; 4]>::try_from(d).ok())
        {
            over(d, s, tint, bgra);
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> Rgba {
        read_pixel(self.canvas.data, self.canvas.width, self.canvas.order, x, y)
    }
}

fn over(d: &mut [u8; 4], s: [u8; 4], tint: Option<Rgba>, bgra: bool) {
    if s[3] == 0 {
        return;
    }
    let px = match tint {
        Some(c) => {
            let ca = mul255(u32::from(s[3]), u32::from(c.a));
            [
                mul255(u32::from(c.r), ca) as u8,
                mul255(u32::from(c.g), ca) as u8,
                mul255(u32::from(c.b), ca) as u8,
                ca as u8,
            ]
        }
        None => s,
    };
    let sc = if bgra {
        [px[2], px[1], px[0], px[3]]
    } else {
        px
    };
    let inv = 255 - u32::from(px[3]);
    for (dst, src) in d.iter_mut().zip(sc) {
        *dst = (u32::from(src) + mul255(u32::from(*dst), inv)) as u8;
    }
}

fn raster(sp: &mut tiny_skia::Pixmap, path: &tiny_skia::Path, c: Rgba, stroke: Option<f32>) {
    sp.fill(tiny_skia::Color::TRANSPARENT);
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(c.r, c.g, c.b, c.a);
    paint.anti_alias = true;
    match stroke {
        Some(sw) => {
            let st = tiny_skia::Stroke {
                width: sw,
                ..Default::default()
            };
            sp.stroke_path(path, &paint, &st, tiny_skia::Transform::identity(), None);
        }
        None => {
            sp.fill_path(
                path,
                &paint,
                tiny_skia::FillRule::Winding,
                tiny_skia::Transform::identity(),
                None,
            );
        }
    }
}

pub fn render_path(
    w: u32,
    h: u32,
    path: &tiny_skia::Path,
    c: Rgba,
    stroke: Option<f32>,
) -> Option<crate::Image> {
    let mut sp = tiny_skia::Pixmap::new(w, h)?;
    raster(&mut sp, path, c, stroke);
    crate::Image::from_premultiplied(w, h, sp.take())
}

pub fn read_pixel(data: &[u8], width: u32, order: PixelOrder, x: u32, y: u32) -> Rgba {
    let i = (y as usize * width as usize + x as usize) * 4;
    let Some(&[c0, c1, c2, a]) = data
        .get(i..i + 4)
        .and_then(|p| <&[u8; 4]>::try_from(p).ok())
    else {
        return Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0,
        };
    };
    let (r, g, b) = match order {
        PixelOrder::Rgba => (c0, c1, c2),
        PixelOrder::Bgra => (c2, c1, c0),
    };
    let un = |c: u8| {
        if a == 0 {
            0
        } else {
            ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
        }
    };
    Rgba {
        r: un(r),
        g: un(g),
        b: un(b),
        a,
    }
}
