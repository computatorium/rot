//! The painter: exact, clipped primitives on a premultiplied 8-bit target.
//!
//! Rot's look is rectangles, 1 px lines and text, so rectangles are filled
//! directly (exact pixel coverage, no anti-aliasing, cheap clipping).
//! Anything with curves or diagonals (check marks, future icons and
//! canvases) goes through `tiny-skia` into a scratch pixmap that is then
//! composited with the same clip. Targets are tiny-skia-compatible RGBA or
//! `wl_shm` BGRA; colours are swizzled here, never by callers.
//!
//! A GPU painter would implement the same methods (see the "Native
//! platform" section of docs/ARCHITECTURE.md).

use rot_text::{Canvas, PixelOrder, TextLayout, TextSystem};
use rot_theme::Rgba;

use crate::geom::PxRect;

pub struct Painter<'a> {
    pub(crate) canvas: Canvas<'a>,
    scratch: Option<tiny_skia::Pixmap>,
}

#[inline]
fn mul255(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

impl<'a> Painter<'a> {
    /// Paint into `data` (`width * height * 4` bytes, premultiplied).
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

    /// Replace the clip (intersected with the target).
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

    /// The pixels of canvas row-span `r` (already clipped), one slice per
    /// row.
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

    /// Fill a rectangle (source-over; opaque colours overwrite).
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

    /// Make a rectangle fully transparent (for surfaces that show what is
    /// behind them between their widgets).
    pub fn clear(&mut self, r: PxRect) {
        let r = r.intersect(&self.clip());
        if r.is_empty() {
            return;
        }
        for row in self.rows(r) {
            row.fill(0);
        }
    }

    /// A `w`-pixel frame just inside `r`.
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

    /// Precision bevel of `w` pixels inside `r`: light top/left and dark
    /// bottom/right when raised, swapped when recessed. The corners belong
    /// to the top/left edge on the top-left and to the bottom/right edge on
    /// the bottom-right.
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

    /// Draw a text layout with its top-left at `(x, y)` physical px.
    pub fn text(&mut self, ts: &mut TextSystem, l: &TextLayout, x: f32, y: f32, c: Rgba) {
        ts.draw(l, &mut self.canvas, (x, y), c);
    }

    /// Fill a tiny-skia path (anti-aliased) in `c`. `area` is the path's
    /// physical bounding box; the path is in coordinates relative to it.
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
        // Take the scratch out for the borrow of the canvas.
        let Some(sp) = self.scratch.take() else {
            return;
        };
        self.composite(area, vis, sp.data(), sw, None);
        self.scratch = Some(sp);
    }

    /// Draw `img` into `dest` (physical px), clipped. `tint`: paint the
    /// image's coverage in this colour (symbolic icons follow the text
    /// colour).
    ///
    /// The painter never resamples: `dest` must be exactly the image's size
    /// (get that size from [`crate::PaintCx::scaled`], which resamples once
    /// and caches). A mismatch is a bug in the caller: a debug assertion,
    /// and in release builds the same nearest-pixel blit as
    /// [`Painter::image_nearest`].
    pub fn image(&mut self, img: &crate::Image, dest: PxRect, tint: Option<Rgba>) {
        debug_assert!(
            (dest.w(), dest.h()) == (img.width() as i32, img.height() as i32),
            "Painter::image needs an exact-size destination (use PaintCx::scaled)"
        );
        self.image_nearest(img, dest, tint);
    }

    /// Draw `img` stretched into `dest` by picking the nearest source pixel
    /// (no filtering, no allocation), clipped. For images too large to
    /// cache a resampled copy of, such as a zoomed picture.
    pub fn image_nearest(&mut self, img: &crate::Image, dest: PxRect, tint: Option<Rgba>) {
        let vis = dest.intersect(&self.clip());
        let (iw, ih) = (i64::from(img.width()), i64::from(img.height()));
        let (dw, dh) = (i64::from(dest.w()), i64::from(dest.h()));
        if vis.is_empty() || iw == 0 || ih == 0 || dw <= 0 || dh <= 0 {
            return;
        }
        let src = img.data();
        for y in vis.y0..vis.y1 {
            // Sample at the pixel's centre; for equal sizes this is the
            // identity.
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

    /// Source-over a premultiplied RGBA source (`sw` px per row, origin at
    /// `area`'s top-left) into the visible part `vis`.
    fn composite(&mut self, area: PxRect, vis: PxRect, src: &[u8], sw: usize, tint: Option<Rgba>) {
        for y in vis.y0..vis.y1 {
            for x in vis.x0..vis.x1 {
                let si = ((y - area.y0) as usize * sw + (x - area.x0) as usize) * 4;
                if let Some(px) = src
                    .get(si..si + 4)
                    .and_then(|p| <[u8; 4]>::try_from(p).ok())
                {
                    self.put(x, y, px, tint);
                }
            }
        }
    }

    /// Source-over one premultiplied RGBA pixel at canvas `(x, y)`, which
    /// the caller has clipped to the canvas.
    fn put(&mut self, x: i32, y: i32, s: [u8; 4], tint: Option<Rgba>) {
        let a = u32::from(s[3]);
        if a == 0 {
            return;
        }
        let px = match tint {
            Some(c) => {
                let ca = mul255(a, u32::from(c.a));
                [
                    mul255(u32::from(c.r), ca) as u8,
                    mul255(u32::from(c.g), ca) as u8,
                    mul255(u32::from(c.b), ca) as u8,
                    ca as u8,
                ]
            }
            None => s,
        };
        let a = u32::from(px[3]);
        let stride = self.canvas.width as usize * 4;
        let di = y as usize * stride + x as usize * 4;
        let sc = if self.canvas.order == PixelOrder::Bgra {
            [px[2], px[1], px[0], px[3]]
        } else {
            px
        };
        if let Some(d) = self.canvas.data.get_mut(di..di + 4) {
            for (dst, src) in d.iter_mut().zip(sc) {
                *dst = (u32::from(src) + mul255(u32::from(*dst), 255 - a)) as u8;
            }
        }
    }

    /// Read one pixel back as straight RGBA (tests, diagnostics).
    pub fn pixel(&self, x: u32, y: u32) -> Rgba {
        read_pixel(self.canvas.data, self.canvas.width, self.canvas.order, x, y)
    }
}

/// Draw `path` in `c` into the (cleared) pixmap, anti-aliased.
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

/// Rasterize `path` (coordinates relative to its `w` x `h` box) once into
/// an image of exactly that size, for shapes that are drawn every frame:
/// the image blits without allocating ([`Painter::image`]), the path does
/// not, so a widget keeps the image until its size or colour changes.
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

/// Read one pixel of a premultiplied buffer as straight (unpremultiplied) RGBA.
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

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = Rgba::rgb(200, 10, 20);

    #[test]
    fn fill_is_exact_and_clipped_in_both_orders() {
        for order in [PixelOrder::Rgba, PixelOrder::Bgra] {
            let mut buf = vec![0u8; 10 * 10 * 4];
            let mut p = Painter::new(&mut buf, 10, 10, order);
            p.set_clip(PxRect::new(0, 0, 5, 10));
            p.fill(PxRect::new(2, 2, 8, 4), RED);
            assert_eq!(p.pixel(2, 2), RED);
            assert_eq!(p.pixel(4, 3), RED);
            assert_eq!(p.pixel(5, 3).a, 0, "clip violated");
            assert_eq!(p.pixel(2, 4).a, 0, "end is exclusive");
        }
        let mut buf = vec![0u8; 4 * 4 * 4];
        let mut p = Painter::new(&mut buf, 4, 4, PixelOrder::Bgra);
        p.fill(PxRect::new(0, 0, 1, 1), RED);
        assert_eq!(
            &buf[0..4],
            &[20, 10, 200, 255],
            "BGRA byte order for wl_shm"
        );
    }

    #[test]
    fn bevel_corners_and_widths() {
        let light = Rgba::rgb(250, 250, 250);
        let dark = Rgba::rgb(5, 5, 5);
        let mut buf = vec![0u8; 8 * 8 * 4];
        let mut p = Painter::new(&mut buf, 8, 8, PixelOrder::Rgba);
        p.bevel(PxRect::new(0, 0, 8, 8), 1, true, light, dark);
        assert_eq!(p.pixel(0, 0), light);
        assert_eq!(p.pixel(6, 0), light);
        assert_eq!(
            p.pixel(7, 0),
            dark,
            "top-right corner belongs to the dark edge"
        );
        assert_eq!(
            p.pixel(0, 7),
            dark,
            "bottom-left corner belongs to the dark edge"
        );
        assert_eq!(p.pixel(7, 7), dark);
        assert_eq!(p.pixel(0, 6), light);
        assert_eq!(p.pixel(1, 1).a, 0, "1 px only");
        p.bevel(PxRect::new(0, 0, 8, 8), 1, false, light, dark);
        assert_eq!(p.pixel(0, 0), dark);
        assert_eq!(p.pixel(7, 7), light);
    }

    #[test]
    fn translucent_fill_blends() {
        let mut buf = vec![0u8; 4];
        let mut p = Painter::new(&mut buf, 1, 1, PixelOrder::Rgba);
        p.fill(PxRect::new(0, 0, 1, 1), Rgba::rgb(0, 0, 0));
        p.fill(
            PxRect::new(0, 0, 1, 1),
            Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 128,
            },
        );
        let px = p.pixel(0, 0);
        assert_eq!(px.a, 255);
        assert_eq!(px.r, 128);
    }
}
