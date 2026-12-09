//! Glyph rasterization (swash) and compositing into a pixmap.

use std::hash::{Hash, Hasher};

use parley::PositionedLayoutItem;
use swash::FontRef;
use swash::scale::image::Content;
use swash::scale::{Render, Source, StrikeWith};
use swash::zeno::{Format, Vector};

use crate::cache::{GlyphKey, GlyphMask, MaskKind};
use crate::{Antialias, Rgba, TextLayout, TextSystem};

/// Horizontal subpixel positions per pixel (glyph x is quantized to 1/4 px).
const SUBPIXEL_BUCKETS: u8 = 4;

/// Byte order of the target pixels. tiny-skia pixmaps are premultiplied
/// RGBA; `wl_shm` ARGB8888 is premultiplied BGRA in memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PixelOrder {
    #[default]
    Rgba,
    Bgra,
}

/// A premultiplied 8-bit target with a clip rectangle (physical px).
pub struct Canvas<'a> {
    pub data: &'a mut [u8],
    pub width: u32,
    pub height: u32,
    pub order: PixelOrder,
    /// Clip as `(x0, y0, x1, y1)`, exclusive end.
    pub clip: (i32, i32, i32, i32),
}

impl<'a> Canvas<'a> {
    /// Whole-pixmap canvas. `data` should hold `width * height * 4` bytes;
    /// a shorter buffer is drawn into as far as it goes, never past it.
    pub fn new(data: &'a mut [u8], width: u32, height: u32, order: PixelOrder) -> Canvas<'a> {
        debug_assert_eq!(data.len(), width as usize * height as usize * 4);
        let clip = (0, 0, width as i32, height as i32);
        Canvas {
            data,
            width,
            height,
            order,
            clip,
        }
    }

    /// Intersect the clip with `(x0, y0, x1, y1)`.
    pub fn with_clip(mut self, c: (i32, i32, i32, i32)) -> Canvas<'a> {
        self.clip = (
            self.clip.0.max(c.0),
            self.clip.1.max(c.1),
            self.clip.2.min(c.2),
            self.clip.3.min(c.3),
        );
        self
    }
}

#[inline]
fn mul255(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

impl TextSystem {
    /// Draw `layout` with its top-left at `origin` (physical px). Spans
    /// without their own colour use `color`.
    pub fn draw(
        &mut self,
        layout: &TextLayout,
        canvas: &mut Canvas<'_>,
        origin: (f32, f32),
        color: Rgba,
    ) {
        let (cx0, cy0, cx1, cy1) = canvas.clip;
        if cx0 >= cx1 || cy0 >= cy1 {
            return;
        }
        // Backgrounds first, so no glyph of a neighbouring run is painted over.
        for line in layout.inner.lines() {
            let m = line.metrics();
            let (top, bottom) = (origin.1 + m.block_min_coord, origin.1 + m.block_max_coord);
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                if let Some(bg) = run.style().brush.bg {
                    let x = origin.0 + run.offset();
                    fill_rect(
                        canvas,
                        span_px(x, run.advance()),
                        span_px(top, bottom - top),
                        bg,
                    );
                }
            }
        }
        let mode = self.config.antialias;
        let hint_max = self.config.hint_max_px;
        for line in layout.inner.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let style = run.style();
                let col = style.brush.fg.unwrap_or(color);
                let r = run.run();
                let font = r.font();
                let size = r.font_size();
                let coords = r.normalized_coords();
                let synth = r.synthesis();
                let hinted = size <= hint_max;
                let mut h = std::collections::hash_map::DefaultHasher::new();
                for c in coords {
                    c.to_bits().hash(&mut h);
                }
                synth.embolden().hash(&mut h);
                synth.skew().map(f32::to_bits).hash(&mut h);
                let variant = if coords.is_empty() && !synth.any() {
                    0
                } else {
                    h.finish()
                };
                let Some(fref) = FontRef::from_index(font.data.data(), font.index as usize) else {
                    continue;
                };
                let baseline_y = rot_base::px(origin.1 + run.baseline(), 1.0);
                // Pass 1: place glyphs, collect cache misses.
                self.placed.clear();
                let mut misses = 0;
                for g in run.positioned_glyphs() {
                    let gx = origin.0 + g.x;
                    let mut px = gx.floor();
                    let mut bucket =
                        rot_base::px((gx - px) * f32::from(SUBPIXEL_BUCKETS), 1.0) as u8;
                    if bucket >= SUBPIXEL_BUCKETS {
                        px += 1.0;
                        bucket = 0;
                    }
                    let gy = baseline_y + rot_base::px(g.y - run.baseline(), 1.0);
                    let key = GlyphKey {
                        font: font.data.id(),
                        font_index: font.index,
                        glyph: g.id,
                        size_64: rot_base::px(size * 64.0, 1.0) as u32,
                        x_bucket: bucket,
                        mode: mode as u8,
                        hinted,
                        variant,
                    };
                    if self.cache.get(&key).is_none() {
                        misses += 1;
                    }
                    self.placed.push((key, px as i32, gy));
                }
                // Pass 2: rasterize misses with one scaler for the run.
                if misses > 0 {
                    let mut scaler = self
                        .scx
                        .builder(fref)
                        .size(size)
                        .hint(hinted)
                        .normalized_coords(coords.iter().map(|c| c.to_bits()))
                        .build();
                    for (key, _, _) in &self.placed {
                        if self.cache.peek(key).is_none() {
                            let m = rasterize(
                                &mut scaler,
                                key.glyph,
                                key.x_bucket,
                                mode,
                                synth.embolden(),
                                synth.skew(),
                            );
                            self.cache.insert(*key, m);
                        }
                    }
                }
                // Pass 3: composite.
                for (key, x, y) in &self.placed {
                    if let Some(m) = self.cache.peek(key) {
                        blit(canvas, m, *x, *y, col);
                    }
                }
                // Decorations over the glyphs, from the font's own metrics
                // unless the span overrode them.
                let fm = r.font_metrics();
                let x = origin.0 + run.offset();
                let xs = span_px(x, run.advance());
                let base = origin.1 + run.baseline();
                for (deco, offset, size) in [
                    (&style.underline, fm.underline_offset, fm.underline_size),
                    (
                        &style.strikethrough,
                        fm.strikethrough_offset,
                        fm.strikethrough_size,
                    ),
                ] {
                    let Some(d) = deco else { continue };
                    let thick = d.size.unwrap_or(size).max(1.0);
                    let top = base - d.offset.unwrap_or(offset);
                    fill_rect(canvas, xs, span_px(top, thick), d.brush.fg.unwrap_or(col));
                }
            }
        }
    }
}

/// A `[start, end)` pixel span for a float start and length: both edges
/// rounded, at least one pixel thick.
fn span_px(start: f32, len: f32) -> (i32, i32) {
    let a = rot_base::px(start, 1.0);
    let b = rot_base::px(start + len, 1.0);
    (a, b.max(a.saturating_add(1)))
}

/// Source-over blend of `(r, g, b)` at alpha `a` into one pixel (already in
/// the canvas byte order).
#[inline]
fn blend_px(d: &mut [u8; 4], r: u32, g: u32, b: u32, a: u32) {
    let inv = 255 - a;
    d[0] = (mul255(r, a) + mul255(u32::from(d[0]), inv)) as u8;
    d[1] = (mul255(g, a) + mul255(u32::from(d[1]), inv)) as u8;
    d[2] = (mul255(b, a) + mul255(u32::from(d[2]), inv)) as u8;
    d[3] = (a + mul255(u32::from(d[3]), inv)) as u8;
}

/// Fill the pixel columns `xs` and rows `ys` (each `[start, end)`), clipped
/// to the canvas clip, with `color` source-over.
fn fill_rect(c: &mut Canvas<'_>, xs: (i32, i32), ys: (i32, i32), color: Rgba) {
    let w = c.width as usize;
    let bounds = |lo: i32, hi: i32, (a, b): (i32, i32), max: usize| {
        let max = i32::try_from(max).unwrap_or(i32::MAX);
        (a.max(lo).max(0), b.min(hi).min(max))
    };
    let (x0, x1) = bounds(c.clip.0, c.clip.2, xs, w);
    let (y0, y1) = bounds(c.clip.1, c.clip.3, ys, c.height as usize);
    if x0 >= x1 || y0 >= y1 || color.a == 0 {
        return;
    }
    let (r, b) = match c.order {
        PixelOrder::Rgba => (u32::from(color.r), u32::from(color.b)),
        PixelOrder::Bgra => (u32::from(color.b), u32::from(color.r)),
    };
    let (g, a) = (u32::from(color.g), u32::from(color.a));
    let rows = c
        .data
        .chunks_exact_mut(w * 4)
        .skip(y0 as usize)
        .take((y1 - y0) as usize);
    for row in rows {
        let px = row.as_chunks_mut::<4>().0;
        for d in px.iter_mut().skip(x0 as usize).take((x1 - x0) as usize) {
            blend_px(d, r, g, b, a);
        }
    }
}

fn rasterize(
    scaler: &mut swash::scale::Scaler<'_>,
    glyph: u32,
    bucket: u8,
    mode: Antialias,
    embolden: bool,
    skew: Option<f32>,
) -> GlyphMask {
    let Ok(gid) = u16::try_from(glyph) else {
        return GlyphMask::empty();
    };
    let format = match mode {
        Antialias::Grayscale => Format::Alpha,
        Antialias::SubpixelRgb => Format::Subpixel,
        Antialias::SubpixelBgr => Format::subpixel_bgra(),
    };
    let sources = [
        Source::ColorOutline(0),
        Source::ColorBitmap(StrikeWith::BestFit),
        Source::Outline,
    ];
    let mut r = Render::new(&sources);
    r.format(format).offset(Vector::new(
        f32::from(bucket) / f32::from(SUBPIXEL_BUCKETS),
        0.0,
    ));
    if embolden {
        r.embolden(0.5);
    }
    if let Some(deg) = skew {
        r.transform(Some(swash::zeno::Transform::skew(
            swash::zeno::Angle::from_degrees(deg),
            swash::zeno::Angle::ZERO,
        )));
    }
    let Some(img) = r.render(scaler, gid) else {
        return GlyphMask::empty();
    };
    let kind = match img.content {
        Content::Mask => MaskKind::Alpha,
        Content::SubpixelMask => MaskKind::Subpixel,
        Content::Color => MaskKind::Color,
    };
    let mut data = img.data;
    if kind == MaskKind::Color {
        // swash yields straight alpha; blend expects premultiplied.
        for p in data.as_chunks_mut::<4>().0 {
            let a = u32::from(p[3]);
            for c in &mut p[..3] {
                *c = mul255(u32::from(*c), a) as u8;
            }
        }
    }
    GlyphMask {
        left: img.placement.left,
        top: img.placement.top,
        width: img.placement.width,
        height: img.placement.height,
        kind,
        data,
    }
}

/// Composite one glyph mask with source-over at pen position (`x`, baseline `y`).
fn blit(c: &mut Canvas<'_>, m: &GlyphMask, x: i32, y: i32, color: Rgba) {
    if m.width == 0 || m.height == 0 {
        return;
    }
    let x0 = x + m.left;
    let y0 = y - m.top;
    let (cx0, cy0, cx1, cy1) = c.clip;
    let sx0 = (cx0 - x0).max(0);
    let sy0 = (cy0 - y0).max(0);
    let sx1 = (cx1 - x0).min(m.width as i32);
    let sy1 = (cy1 - y0).min(m.height as i32);
    if sx0 >= sx1 || sy0 >= sy1 {
        return;
    }
    let (r, b) = match c.order {
        PixelOrder::Rgba => (u32::from(color.r), u32::from(color.b)),
        PixelOrder::Bgra => (u32::from(color.b), u32::from(color.r)),
    };
    let (g, ca) = (u32::from(color.g), u32::from(color.a));
    let stride = c.width as usize * 4;
    let w = m.width as usize;
    for sy in sy0..sy1 {
        let row = (y0 + sy) as usize * stride;
        for sx in sx0..sx1 {
            let di = row + (x0 + sx) as usize * 4;
            // The canvas and mask are sized by their callers; a short buffer skips the pixel.
            let Some(d) = c
                .data
                .get_mut(di..di + 4)
                .and_then(|d| <&mut [u8; 4]>::try_from(d).ok())
            else {
                continue;
            };
            match m.kind {
                MaskKind::Alpha => {
                    let Some(&cov) = m.data.get(sy as usize * w + sx as usize) else {
                        continue;
                    };
                    let cov = u32::from(cov);
                    if cov == 0 {
                        continue;
                    }
                    blend_px(d, r, g, b, mul255(cov, ca));
                }
                MaskKind::Subpixel => {
                    let si = (sy as usize * w + sx as usize) * 4;
                    let Some(&[c0, c1, c2, _]) = m
                        .data
                        .get(si..si + 4)
                        .and_then(|s| <&[u8; 4]>::try_from(s).ok())
                    else {
                        continue;
                    };
                    let mut cov = [u32::from(c0), u32::from(c1), u32::from(c2)];
                    if c.order == PixelOrder::Bgra {
                        cov.swap(0, 2);
                    }
                    if cov == [0, 0, 0] {
                        continue;
                    }
                    let src = [r, g, b];
                    let mut amax = 0;
                    for ((dst, &cv), &sv) in d.iter_mut().zip(&cov).zip(&src) {
                        let a = mul255(cv, ca);
                        amax = amax.max(a);
                        *dst = (mul255(sv, a) + mul255(u32::from(*dst), 255 - a)) as u8;
                    }
                    d[3] = (amax + mul255(u32::from(d[3]), 255 - amax)) as u8;
                }
                MaskKind::Color => {
                    let si = (sy as usize * w + sx as usize) * 4;
                    let Some(s) = m
                        .data
                        .get(si..si + 4)
                        .and_then(|s| <&[u8; 4]>::try_from(s).ok())
                    else {
                        continue;
                    };
                    let a = mul255(u32::from(s[3]), ca);
                    if a == 0 {
                        continue;
                    }
                    let (sr, sb) = match c.order {
                        PixelOrder::Rgba => (s[0], s[2]),
                        PixelOrder::Bgra => (s[2], s[0]),
                    };
                    let inv = 255 - a;
                    d[0] = (mul255(u32::from(sr), ca) + mul255(u32::from(d[0]), inv)) as u8;
                    d[1] = (mul255(u32::from(s[1]), ca) + mul255(u32::from(d[1]), inv)) as u8;
                    d[2] = (mul255(u32::from(sb), ca) + mul255(u32::from(d[2]), inv)) as u8;
                    d[3] = (a + mul255(u32::from(d[3]), inv)) as u8;
                }
            }
        }
    }
}
