use super::point::luma;
use super::{Ctx, Raster, blend, par_bands, par_rows};

fn scale_px(p: &mut [u8; 4], f: u32) {
    for c in p.iter_mut().take(3) {
        *c = ((u32::from(*c) * f) >> 8).min(255) as u8;
    }
}

pub fn vignette(amount: f32, reach: f32, k: f32, img: &mut Raster) {
    let (w, h) = (img.w as f32, img.h as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let norm = 1.0 / (cx * cx + cy * cy);
    let a = amount * k;
    let span = (1.0 - reach).max(0.01);
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let dy = y as f32 + 0.5 - cy;
        let dy2 = dy * dy * norm;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - cx;
            let s = ((dx * dx * norm + dy2 - reach) / span).clamp(0.0, 1.0);
            let f = 1.0 - a * s * s * (3.0 - 2.0 * s);
            scale_px(p, (f * 256.0) as u32);
        }
    });
}

pub fn grain(amount: f32, k: f32, seed: u32, img: &mut Raster) {
    let level = (amount * k * 96.0) as i32;
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let mut s = (y as u32 + 1)
            .wrapping_mul(0x9E37_79B9)
            .wrapping_add(seed.wrapping_mul(0x85EB_CA6B))
            | 1;
        for p in row.as_chunks_mut::<4>().0 {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let n = (((s >> 24) as i32 - 128) * level) >> 7;
            for c in p.iter_mut().take(3) {
                *c = (i32::from(*c) + n).clamp(0, 255) as u8;
            }
        }
    });
}

fn blur_rows(src: &Raster, r: usize) -> Raster {
    let mut out = src.clone();
    let stride = src.stride();
    par_rows(&mut out.px, stride, |y, row| {
        let line = src.row(y);
        let (px, _) = line.as_chunks::<4>();
        let mut prefix: Vec<[u32; 3]> = Vec::with_capacity(px.len() + 1);
        prefix.push([0; 3]);
        let mut acc = [0u32; 3];
        for p in px {
            for (a, c) in acc.iter_mut().zip(p) {
                *a += u32::from(*c);
            }
            prefix.push(acc);
        }
        for (x, o) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let lo = x.saturating_sub(r);
            let hi = (x + r + 1).min(px.len());
            let n = (hi - lo).max(1) as u32;
            let a = prefix.get(lo).copied().unwrap_or([0; 3]);
            let b = prefix.get(hi).copied().unwrap_or([0; 3]);
            for ((c, hi), lo) in o.iter_mut().zip(b).zip(a) {
                *c = ((hi - lo) / n) as u8;
            }
        }
    });
    out
}

fn blur_columns(src: &Raster, r: usize) -> Raster {
    let mut out = src.clone();
    let stride = src.stride();
    let mut acc: Vec<[u32; 3]> = vec![[0; 3]; src.w];
    let add = |acc: &mut Vec<[u32; 3]>, y: usize, sign: i32| {
        for (a, p) in acc.iter_mut().zip(src.row(y).as_chunks::<4>().0) {
            for (s, c) in a.iter_mut().zip(p) {
                *s = (*s as i32 + sign * i32::from(*c)) as u32;
            }
        }
    };
    for y in 0..=r.min(src.h - 1) {
        add(&mut acc, y, 1);
    }
    for (y, row) in out.px.chunks_exact_mut(stride).enumerate() {
        let lo = y.saturating_sub(r);
        let hi = (y + r).min(src.h - 1);
        let n = (hi - lo + 1) as u32;
        for (o, a) in row.as_chunks_mut::<4>().0.iter_mut().zip(&acc) {
            for (c, s) in o.iter_mut().zip(a) {
                *c = (s / n) as u8;
            }
        }
        if y + r + 1 < src.h {
            add(&mut acc, y + r + 1, 1);
        }
        if y >= r {
            add(&mut acc, y - r, -1);
        }
    }
    out
}

pub fn box_blur(src: &Raster, r: usize) -> Raster {
    if r == 0 {
        return src.clone();
    }
    let r = r.min(src.w.min(src.h) / 2).max(1);
    blur_columns(&blur_columns(&blur_rows(&blur_rows(src, r), r), r), r)
}

pub fn blur(radius: f32, k: f32, img: &mut Raster) {
    let r = (radius * k * img.w.min(img.h) as f32) as usize;
    if r > 0 {
        *img = box_blur(img, r);
    }
}

pub fn sharpen(amount: f32, k: f32, img: &mut Raster) {
    let soft = box_blur(img, (img.w.min(img.h) / 200).max(1));
    let a = (amount * k * 256.0) as i32;
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        for (p, s) in row.iter_mut().zip(soft.row(y)).enumerate() {
            if p % 4 == 3 {
                continue;
            }
            let (o, s) = s;
            let v = i32::from(*o) + (((i32::from(*o) - i32::from(*s)) * a) >> 8);
            *o = v.clamp(0, 255) as u8;
        }
    });
}

pub fn pixelate(cells: f32, k: f32, img: &mut Raster) {
    let short = img.w.min(img.h) as f32;
    let cells = short + (cells - short) * k;
    let b = ((short / cells.max(1.0)) as usize).max(1);
    if b < 2 {
        return;
    }
    let (w, stride) = (img.w, img.stride());
    par_bands(&mut img.px, stride, b, |_, band| {
        let rows = band.len() / stride;
        let mut avg = Vec::with_capacity(w.div_ceil(b));
        for bx in (0..w).step_by(b) {
            let x1 = (bx + b).min(w);
            let mut sum = [0u32; 3];
            for row in band.chunks_exact(stride) {
                for p in row.get(bx * 4..x1 * 4).unwrap_or(&[]).as_chunks::<4>().0 {
                    for (s, c) in sum.iter_mut().zip(p) {
                        *s += u32::from(*c);
                    }
                }
            }
            let n = ((x1 - bx) * rows).max(1) as u32;
            avg.push([
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                255,
            ]);
        }
        for row in band.chunks_exact_mut(stride) {
            for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if let Some(c) = avg.get(x / b) {
                    *p = *c;
                }
            }
        }
    });
}

pub fn edge(keep: f32, ink: bool, gain: f32, k: f32, img: &mut Raster) {
    let orig = img.clone();
    let (w, h) = (img.w, img.h);
    let plane: Vec<u8> = orig.px.as_chunks::<4>().0.iter().map(luma).collect();
    let at = |x: i64, y: i64| -> i32 {
        let x = x.clamp(0, w as i64 - 1) as usize;
        let y = y.clamp(0, h as i64 - 1) as usize;
        plane.get(y * w + x).copied().map_or(0, i32::from)
    };
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let y = y as i64;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = x as i64;
            let gx = at(x + 1, y - 1) + 2 * at(x + 1, y) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2 * at(x - 1, y)
                - at(x - 1, y + 1);
            let gy = at(x - 1, y + 1) + 2 * at(x, y + 1) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2 * at(x, y - 1)
                - at(x + 1, y - 1);
            let mag = (((gx.abs() + gy.abs()) as f32 * gain) as i32).clamp(0, 255);
            let line = if ink { 255 - mag } else { mag };
            let src = orig.at(x, y);
            for (c, s) in p.iter_mut().zip(src).take(3) {
                *c = (line as f32 + (f32::from(s) - line as f32) * keep) as u8;
            }
        }
    });
    blend(img, &orig, k);
}

pub fn halftone(cells: f32, colour: bool, k: f32, img: &mut Raster) {
    let orig = img.clone();
    let c = ((img.w.min(img.h) as f32 / cells.max(1.0)) as usize).max(3);
    let (w, h) = (img.w, img.h);
    let (nx, ny) = (w.div_ceil(c), h.div_ceil(c));
    let mut sums = vec![[0u32; 4]; nx * ny];
    for y in 0..h {
        for (x, p) in orig.row(y).as_chunks::<4>().0.iter().enumerate() {
            if let Some(s) = sums.get_mut((y / c) * nx + x / c) {
                s[0] += u32::from(p[0]);
                s[1] += u32::from(p[1]);
                s[2] += u32::from(p[2]);
                s[3] += 1;
            }
        }
    }
    let cells: Vec<[u8; 4]> = sums
        .iter()
        .map(|s| {
            let n = s[3].max(1);
            [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8, 255]
        })
        .collect();
    let half = c as f32 / 2.0;
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let cy = y / c;
        let dy = (y % c) as f32 + 0.5 - half;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let avg = cells
                .get(cy * nx + x / c)
                .copied()
                .unwrap_or([0, 0, 0, 255]);
            let dx = (x % c) as f32 + 0.5 - half;
            let l = f32::from(luma(&avg)) / 255.0;
            let cover = if colour { l } else { 1.0 - l };
            let radius = half * 1.42 * cover.sqrt();
            let inside = dx * dx + dy * dy <= radius * radius;
            *p = match (colour, inside) {
                (true, true) => avg,
                (true, false) => [0, 0, 0, 255],
                (false, true) => [0, 0, 0, 255],
                (false, false) => [255, 255, 255, 255],
            };
        }
    });
    blend(img, &orig, k);
}

pub fn ascii(cols: f32, colour: bool, k: f32, img: &mut Raster, ctx: &Ctx<'_>) {
    let Some(glyphs) = ctx.glyphs else { return };
    let want_w = (img.w as f32 / cols.max(1.0)).max(2.0);
    let Some(atlas) = glyphs.atlas((want_w * 2.0) as usize) else {
        return;
    };
    let (cw, ch) = (atlas.cell_w.max(1), atlas.cell_h.max(1));
    let orig = img.clone();
    let (w, stride) = (img.w, img.stride());
    par_bands(&mut img.px, stride, ch, |_, band| {
        let rows = band.len() / stride;
        let mut cells = Vec::with_capacity(w.div_ceil(cw));
        for bx in (0..w).step_by(cw) {
            let x1 = (bx + cw).min(w);
            let mut sum = [0u32; 3];
            for row in band.chunks_exact(stride) {
                for p in row.get(bx * 4..x1 * 4).unwrap_or(&[]).as_chunks::<4>().0 {
                    for (s, c) in sum.iter_mut().zip(p) {
                        *s += u32::from(*c);
                    }
                }
            }
            let n = ((x1 - bx) * rows).max(1) as u32;
            cells.push([
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                255,
            ]);
        }
        for (ry, row) in band.chunks_exact_mut(stride).enumerate() {
            for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let avg = cells.get(x / cw).copied().unwrap_or([0, 0, 0, 255]);
                let idx = (usize::from(luma(&avg)) * atlas.count / 256).min(atlas.count - 1);
                let a = atlas
                    .glyph(idx)
                    .get(ry * atlas.cell_w + x % cw)
                    .copied()
                    .map_or(0, u32::from);
                let ink = if colour { avg } else { [255, 255, 255, 255] };
                for (c, s) in p.iter_mut().zip(ink).take(3) {
                    *c = ((u32::from(s) * a) / 255) as u8;
                }
            }
        }
    });
    blend(img, &orig, k);
}

pub fn chroma(shift: f32, k: f32, img: &mut Raster) {
    let s = (shift * k * img.w as f32) as i64;
    if s == 0 {
        return;
    }
    let src = img.clone();
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let y = y as i64;
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = x as i64;
            p[0] = src.at(x + s, y)[0];
            p[2] = src.at(x - s, y)[2];
        }
    });
}

pub fn scanlines(lines: f32, dim: f32, k: f32, img: &mut Raster) {
    let period = (img.h as f32 / lines.max(1.0)).max(2.0);
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let phase = y as f32 / period * std::f32::consts::TAU;
        let f = 1.0 - dim * k * (0.5 - 0.5 * phase.cos());
        let f = (f * 256.0) as u32;
        for p in row.as_chunks_mut::<4>().0 {
            scale_px(p, f);
        }
    });
}
