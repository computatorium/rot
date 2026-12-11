use super::{Raster, blend, par_rows};

pub const IDENTITY: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

#[derive(Clone, Copy, Debug)]
pub struct Tone {
    pub matrix: [f32; 12],
    pub contrast: f32,
    pub brightness: f32,
    pub gamma: f32,
    pub fade: f32,
    pub lift: [f32; 3],
    pub gain: [f32; 3],
}

impl Tone {
    pub const NONE: Tone = Tone {
        matrix: IDENTITY,
        contrast: 1.0,
        brightness: 0.0,
        gamma: 1.0,
        fade: 0.0,
        lift: [0.0; 3],
        gain: [1.0; 3],
    };

    pub const fn saturation(s: f32) -> [f32; 12] {
        let u = 1.0 - s;
        let (r, g, b) = (LUMA[0] * u, LUMA[1] * u, LUMA[2] * u);
        [r + s, g, b, 0.0, r, g + s, b, 0.0, r, g, b + s, 0.0]
    }

    fn curve(&self, x: f32, ch: usize) -> f32 {
        let v = ((x - 0.5) * self.contrast + 0.5 + self.brightness).clamp(0.0, 1.0);
        let v = v.powf(self.gamma);
        let gain = self.gain.get(ch).copied().unwrap_or(1.0);
        let lift = self.lift.get(ch).copied().unwrap_or(0.0);
        let v = v * gain + lift;
        (self.fade + v * (1.0 - self.fade)).clamp(0.0, 1.0)
    }

    pub fn apply(&self, k: f32, img: &mut Raster) {
        let mut m = [0i32; 12];
        for ((o, a), b) in m.iter_mut().zip(IDENTITY).zip(self.matrix) {
            *o = ((a + (b - a) * k) * 256.0) as i32;
        }
        let lut: [[u8; 256]; 3] = std::array::from_fn(|ch| {
            std::array::from_fn(|i| {
                let x = i as f32 / 255.0;
                let v = x + (self.curve(x, ch) - x) * k;
                (v * 255.0 + 0.5) as u8
            })
        });
        let [m0, m1, m2, m3, m4, m5, m6, m7, m8, m9, m10, m11] = m;
        let stride = img.stride();
        par_rows(&mut img.px, stride, |_, row| {
            for p in row.as_chunks_mut::<4>().0 {
                let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
                let nr = ((m0 * r + m1 * g + m2 * b + (m3 << 8)) >> 8).clamp(0, 255) as u8;
                let ng = ((m4 * r + m5 * g + m6 * b + (m7 << 8)) >> 8).clamp(0, 255) as u8;
                let nb = ((m8 * r + m9 * g + m10 * b + (m11 << 8)) >> 8).clamp(0, 255) as u8;
                p[0] = lut[0].get(usize::from(nr)).copied().unwrap_or(nr);
                p[1] = lut[1].get(usize::from(ng)).copied().unwrap_or(ng);
                p[2] = lut[2].get(usize::from(nb)).copied().unwrap_or(nb);
            }
        });
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Ramp {
    pub dark: [u8; 3],
    pub mid: [u8; 3],
    pub light: [u8; 3],
}

impl Ramp {
    fn colour(&self, t: f32) -> [u8; 3] {
        let (a, b, t) = if t < 0.5 {
            (self.dark, self.mid, t * 2.0)
        } else {
            (self.mid, self.light, (t - 0.5) * 2.0)
        };
        std::array::from_fn(|i| {
            let (x, y) = (
                f32::from(a.get(i).copied().unwrap_or(0)),
                f32::from(b.get(i).copied().unwrap_or(0)),
            );
            (x + (y - x) * t) as u8
        })
    }

    pub fn apply(&self, k: f32, img: &mut Raster) {
        let orig = (k < 0.999).then(|| img.clone());
        let lut: Vec<[u8; 3]> = (0..256).map(|i| self.colour(i as f32 / 255.0)).collect();
        let stride = img.stride();
        par_rows(&mut img.px, stride, |_, row| {
            for p in row.as_chunks_mut::<4>().0 {
                let l = luma(p);
                let c = lut.get(usize::from(l)).copied().unwrap_or([l; 3]);
                p[0] = c[0];
                p[1] = c[1];
                p[2] = c[2];
            }
        });
        if let Some(o) = orig {
            blend(img, &o, k);
        }
    }
}

pub fn luma(p: &[u8; 4]) -> u8 {
    ((u32::from(p[0]) * 54 + u32::from(p[1]) * 183 + u32::from(p[2]) * 19) >> 8) as u8
}

pub fn posterise(levels: u8, k: f32, img: &mut Raster) {
    let orig = (k < 0.999).then(|| img.clone());
    let n = f32::from(levels.max(2)) - 1.0;
    let lut: Vec<u8> = (0..256)
        .map(|i| ((i as f32 / 255.0 * n + 0.5).floor() / n * 255.0) as u8)
        .collect();
    let stride = img.stride();
    par_rows(&mut img.px, stride, |_, row| {
        for p in row.as_chunks_mut::<4>().0 {
            for c in p.iter_mut().take(3) {
                *c = lut.get(usize::from(*c)).copied().unwrap_or(*c);
            }
        }
    });
    if let Some(o) = orig {
        blend(img, &o, k);
    }
}

pub fn threshold(level: f32, k: f32, img: &mut Raster) {
    let orig = (k < 0.999).then(|| img.clone());
    let at = (level.clamp(0.0, 1.0) * 255.0) as u8;
    let stride = img.stride();
    par_rows(&mut img.px, stride, |_, row| {
        for p in row.as_chunks_mut::<4>().0 {
            let v = if luma(p) >= at { 255 } else { 0 };
            p[0] = v;
            p[1] = v;
            p[2] = v;
        }
    });
    if let Some(o) = orig {
        blend(img, &o, k);
    }
}

const BAYER: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

pub fn dither(levels: u8, cell: usize, k: f32, img: &mut Raster) {
    let orig = (k < 0.999).then(|| img.clone());
    let step = 255.0 / (f32::from(levels.max(2)) - 1.0);
    let cell = cell.max(1);
    let stride = img.stride();
    par_rows(&mut img.px, stride, |y, row| {
        let bay = BAYER.get((y / cell) % 8).copied().unwrap_or([0; 8]);
        for (x, p) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let t = f32::from(bay.get((x / cell) % 8).copied().unwrap_or(0)) / 64.0 - 0.5;
            for c in p.iter_mut().take(3) {
                let v = f32::from(*c) + t * step;
                *c = ((v / step + 0.5).floor() * step).clamp(0.0, 255.0) as u8;
            }
        }
    });
    if let Some(o) = orig {
        blend(img, &o, k);
    }
}
