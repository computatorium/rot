mod point;
mod remap;
mod spatial;
mod stage;
mod table;

use std::sync::{Arc, OnceLock};

pub use table::{FILTERS, Filter};

const PARALLEL_MIN_BYTES: usize = 1 << 17;
const MAX_THREADS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Raster {
    pub fn new(w: usize, h: usize, px: Vec<u8>) -> Option<Raster> {
        (w > 0 && h > 0 && px.len() == w * h * 4).then_some(Raster { w, h, px })
    }

    pub fn stride(&self) -> usize {
        self.w * 4
    }

    pub fn at(&self, x: i64, y: i64) -> [u8; 4] {
        let x = x.clamp(0, self.w as i64 - 1) as usize;
        let y = y.clamp(0, self.h as i64 - 1) as usize;
        let i = (y * self.w + x) * 4;
        self.px
            .get(i..i + 4)
            .and_then(|s| <[u8; 4]>::try_from(s).ok())
            .unwrap_or([0, 0, 0, 255])
    }

    pub fn row(&self, y: usize) -> &[u8] {
        let s = self.stride();
        self.px.get(y * s..(y + 1) * s).unwrap_or(&[])
    }

    pub fn mirror(&mut self) {
        let stride = self.stride();
        par_rows(&mut self.px, stride, |_, row| {
            let (px, _) = row.as_chunks_mut::<4>();
            px.reverse();
        });
    }

    pub fn fit(&self, max_w: usize) -> Raster {
        if self.w <= max_w || max_w == 0 {
            return self.clone();
        }
        let w = max_w;
        let h = (self.h * w / self.w).max(1);
        let mut out = vec![0u8; w * h * 4];
        par_rows(&mut out, w * 4, |y, row| {
            let y0 = y * self.h / h;
            let y1 = ((y + 1) * self.h / h).max(y0 + 1).min(self.h);
            for (x, o) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x0 = x * self.w / w;
                let x1 = ((x + 1) * self.w / w).max(x0 + 1).min(self.w);
                let mut sum = [0u32; 3];
                let mut n = 0u32;
                for sy in y0..y1 {
                    let src = self.row(sy);
                    for p in src.get(x0 * 4..x1 * 4).unwrap_or(&[]).as_chunks::<4>().0 {
                        for (s, c) in sum.iter_mut().zip(p) {
                            *s += u32::from(*c);
                        }
                        n += 1;
                    }
                }
                let n = n.max(1);
                *o = [
                    (sum[0] / n) as u8,
                    (sum[1] / n) as u8,
                    (sum[2] / n) as u8,
                    255,
                ];
            }
        });
        Raster { w, h, px: out }
    }

    pub fn sheet(tiles: &[Raster]) -> Option<Raster> {
        let first = tiles.first()?;
        let (tw, th) = (first.w, first.h);
        let (w, h) = (tw * 2, th * 2);
        let mut px = vec![0u8; w * h * 4];
        for (i, t) in tiles.iter().take(4).enumerate() {
            let (ox, oy) = ((i % 2) * tw, (i / 2) * th);
            for y in 0..th.min(t.h) {
                let from = t.row(y).get(..tw.min(t.w) * 4).unwrap_or(&[]);
                let at = ((oy + y) * w + ox) * 4;
                if let Some(to) = px.get_mut(at..at + from.len()) {
                    to.copy_from_slice(from);
                }
            }
        }
        Raster::new(w, h, px)
    }
}

pub fn threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(MAX_THREADS)))
}

pub fn par_bands(
    px: &mut [u8],
    stride: usize,
    band_rows: usize,
    f: impl Fn(usize, &mut [u8]) + Sync,
) {
    let band_bytes = stride * band_rows.max(1);
    if stride == 0 || band_bytes == 0 {
        return;
    }
    let bands = px.len().div_ceil(band_bytes);
    let n = threads().min(bands);
    if n <= 1 || px.len() < PARALLEL_MIN_BYTES {
        for (i, band) in px.chunks_mut(band_bytes).enumerate() {
            f(i, band);
        }
        return;
    }
    let per = bands.div_ceil(n);
    std::thread::scope(|s| {
        for (t, chunk) in px.chunks_mut(per * band_bytes).enumerate() {
            let f = &f;
            s.spawn(move || {
                for (i, band) in chunk.chunks_mut(band_bytes).enumerate() {
                    f(t * per + i, band);
                }
            });
        }
    });
}

pub fn par_rows(px: &mut [u8], stride: usize, f: impl Fn(usize, &mut [u8]) + Sync) {
    par_bands(px, stride, 1, f);
}

pub struct Atlas {
    pub cell_w: usize,
    pub cell_h: usize,
    pub coverage: Vec<u8>,
    pub count: usize,
}

impl Atlas {
    pub fn glyph(&self, i: usize) -> &[u8] {
        let n = self.cell_w * self.cell_h;
        self.coverage.get(i * n..(i + 1) * n).unwrap_or(&[])
    }
}

pub trait Glyphs: Sync {
    fn atlas(&self, cell_h: usize) -> Option<Arc<Atlas>>;
}

pub struct Ctx<'a> {
    pub seed: u32,
    pub glyphs: Option<&'a dyn Glyphs>,
}

pub fn render(filter: &Filter, strength: f32, src: &Raster, ctx: &Ctx<'_>) -> Raster {
    let k = if filter.adjustable {
        strength.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let mut img = src.clone();
    for stage in filter.stages {
        stage.apply(k, &mut img, ctx);
    }
    img
}

pub fn blend(img: &mut Raster, orig: &Raster, k: f32) {
    if k >= 0.999 {
        return;
    }
    let t = (k.clamp(0.0, 1.0) * 256.0) as i32;
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        for (o, s) in row.iter_mut().zip(orig.row(y)) {
            let a = i32::from(*s);
            *o = (a + (((i32::from(*o) - a) * t) >> 8)).clamp(0, 255) as u8;
        }
    });
}
