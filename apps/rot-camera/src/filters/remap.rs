use std::sync::{Arc, Mutex, OnceLock};

use super::{Raster, blend, par_rows};

#[derive(Clone, Copy, Debug)]
pub enum Mirror {
    LeftToRight,
    RightToLeft,
    TopToBottom,
    Quad,
}

#[derive(Clone, Copy, Debug)]
pub enum Warp {
    Bulge,
    Pinch,
    Twirl,
    Stretch,
    Ripple,
    Fisheye,
}

fn sample(src: &Raster, x: f32, y: f32) -> [u8; 4] {
    let (fx, fy) = (x.floor(), y.floor());
    let (tx, ty) = (x - fx, y - fy);
    let (ix, iy) = (fx as i64, fy as i64);
    let (a, b, c, d) = (
        src.at(ix, iy),
        src.at(ix + 1, iy),
        src.at(ix, iy + 1),
        src.at(ix + 1, iy + 1),
    );
    std::array::from_fn(|i| {
        let g = |p: [u8; 4]| f32::from(p.get(i).copied().unwrap_or(0));
        let top = g(a) + (g(b) - g(a)) * tx;
        let bottom = g(c) + (g(d) - g(c)) * tx;
        (top + (bottom - top) * ty) as u8
    })
}

#[derive(Clone, Copy, PartialEq)]
struct Key {
    w: usize,
    h: usize,
    id: u32,
    amount: u32,
}

type Map = Arc<Vec<[f32; 2]>>;

const CACHED: usize = 6;

fn cache() -> &'static Mutex<Vec<(Key, Map)>> {
    static CACHE: OnceLock<Mutex<Vec<(Key, Map)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

fn build(w: usize, h: usize, f: impl Fn(f32, f32) -> (f32, f32) + Sync) -> Vec<[f32; 2]> {
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let half = cx.min(cy);
    let inv = 1.0 / half;
    let mut map = vec![[0.0f32; 2]; w * h];
    par_rows(&mut map, w, |y, row| {
        let v = (y as f32 + 0.5 - cy) * inv;
        for (x, o) in row.iter_mut().enumerate() {
            let (su, sv) = f((x as f32 + 0.5 - cx) * inv, v);
            *o = [su * half + cx - 0.5, sv * half + cy - 0.5];
        }
    });
    map
}

fn map_for(key: Key, f: impl Fn(f32, f32) -> (f32, f32) + Sync) -> Map {
    if let Ok(c) = cache().lock()
        && let Some((_, m)) = c.iter().find(|(k, _)| *k == key)
    {
        return m.clone();
    }
    let map = Arc::new(build(key.w, key.h, f));
    if let Ok(mut c) = cache().lock() {
        c.push((key, map.clone()));
        if c.len() > CACHED {
            c.remove(0);
        }
    }
    map
}

fn remap(
    img: &mut Raster,
    smooth: bool,
    id: u32,
    amount: f32,
    f: impl Fn(f32, f32) -> (f32, f32) + Sync,
) {
    let key = Key {
        w: img.w,
        h: img.h,
        id,
        amount: amount.to_bits(),
    };
    let map = map_for(key, f);
    let src = img.clone();
    let (w, stride) = (img.w, img.stride());
    par_rows(&mut img.px, stride, |y, row| {
        let line = map.get(y * w..(y + 1) * w).unwrap_or(&[]);
        for (p, at) in row.as_chunks_mut::<4>().0.iter_mut().zip(line) {
            *p = if smooth {
                sample(&src, at[0], at[1])
            } else {
                src.at((at[0] + 0.5).floor() as i64, (at[1] + 0.5).floor() as i64)
            };
        }
    });
}

pub fn mirror(kind: Mirror, k: f32, img: &mut Raster) {
    let orig = img.clone();
    let id = kind as u32;
    remap(img, false, id, 0.0, |u, v| match kind {
        Mirror::LeftToRight => (fold(u, true), v),
        Mirror::RightToLeft => (fold(u, false), v),
        Mirror::TopToBottom => (u, fold(v, true)),
        Mirror::Quad => (-u.abs(), -v.abs()),
    });
    blend(img, &orig, k);
}

fn fold(t: f32, keep_negative: bool) -> f32 {
    if keep_negative { t.min(-t) } else { t.max(-t) }
}

pub fn kaleido(segments: u8, k: f32, img: &mut Raster) {
    let orig = img.clone();
    let seg = std::f32::consts::TAU / f32::from(segments.max(2));
    remap(img, true, 10 + u32::from(segments), 0.0, |u, v| {
        let r = (u * u + v * v).sqrt();
        let a = v.atan2(u).rem_euclid(seg);
        let a = (a - seg / 2.0).abs();
        (r * a.cos(), r * a.sin())
    });
    blend(img, &orig, k);
}

pub fn warp(kind: Warp, amount: f32, k: f32, img: &mut Raster) {
    let a = amount * k;
    let id = 20 + kind as u32;
    match kind {
        Warp::Bulge => remap(img, true, id, a, |u, v| {
            let r2 = u * u + v * v;
            let f = if r2 < 1.0 { 1.0 - a * (1.0 - r2) } else { 1.0 };
            (u * f, v * f)
        }),
        Warp::Pinch => remap(img, true, id, a, |u, v| {
            let r2 = u * u + v * v;
            let f = if r2 < 1.0 { 1.0 + a * (1.0 - r2) } else { 1.0 };
            (u * f, v * f)
        }),
        Warp::Twirl => remap(img, true, id, a, |u, v| {
            let r = (u * u + v * v).sqrt();
            if r >= 1.0 {
                return (u, v);
            }
            let t = a * (1.0 - r) * (1.0 - r) * std::f32::consts::PI;
            let (s, c) = t.sin_cos();
            (u * c - v * s, u * s + v * c)
        }),
        Warp::Stretch => remap(img, true, id, a, |u, v| {
            let p = 1.0 + a * 1.2;
            (u.signum() * u.abs().powf(p), v)
        }),
        Warp::Ripple => remap(img, true, id, a, |u, v| {
            let r = (u * u + v * v).sqrt();
            let d = a * 0.04 * (r * 28.0).sin();
            let (nx, ny) = if r > 0.0001 {
                (u / r, v / r)
            } else {
                (0.0, 0.0)
            };
            (u + nx * d, v + ny * d)
        }),
        Warp::Fisheye => remap(img, true, id, a, |u, v| {
            let r2 = u * u + v * v;
            let f = 1.0 - a * 0.6 * (1.0 - r2.min(1.0));
            let f = f * (1.0 + a * 0.35 * r2.min(1.0));
            (u * f, v * f)
        }),
    }
}
