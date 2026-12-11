use super::point::{self, Ramp, Tone};
use super::remap::{self, Mirror, Warp};
use super::spatial;
use super::{Ctx, Raster};

#[derive(Clone, Copy, Debug)]
pub enum Stage {
    Tone(Tone),
    Ramp(Ramp),
    Vignette { amount: f32, reach: f32 },
    Grain(f32),
    Blur(f32),
    Sharpen(f32),
    Pixelate(f32),
    Posterise(u8),
    Threshold(f32),
    Dither { levels: u8, cell: usize },
    Edge { keep: f32, ink: bool, gain: f32 },
    Halftone { cells: f32, colour: bool },
    Ascii { cols: f32, colour: bool },
    Mirror(Mirror),
    Kaleido(u8),
    Warp(Warp, f32),
    Chroma(f32),
    Scanlines { lines: f32, dim: f32 },
}

impl Stage {
    pub fn apply(&self, k: f32, img: &mut Raster, ctx: &Ctx<'_>) {
        match *self {
            Stage::Tone(t) => t.apply(k, img),
            Stage::Ramp(r) => r.apply(k, img),
            Stage::Vignette { amount, reach } => spatial::vignette(amount, reach, k, img),
            Stage::Grain(a) => spatial::grain(a, k, ctx.seed, img),
            Stage::Blur(r) => spatial::blur(r, k, img),
            Stage::Sharpen(a) => spatial::sharpen(a, k, img),
            Stage::Pixelate(c) => spatial::pixelate(c, k, img),
            Stage::Posterise(n) => point::posterise(n, k, img),
            Stage::Threshold(l) => point::threshold(l, k, img),
            Stage::Dither { levels, cell } => point::dither(levels, cell, k, img),
            Stage::Edge { keep, ink, gain } => spatial::edge(keep, ink, gain, k, img),
            Stage::Halftone { cells, colour } => spatial::halftone(cells, colour, k, img),
            Stage::Ascii { cols, colour } => spatial::ascii(cols, colour, k, img, ctx),
            Stage::Mirror(m) => remap::mirror(m, k, img),
            Stage::Kaleido(n) => remap::kaleido(n, k, img),
            Stage::Warp(w, a) => remap::warp(w, a, k, img),
            Stage::Chroma(s) => spatial::chroma(s, k, img),
            Stage::Scanlines { lines, dim } => spatial::scanlines(lines, dim, k, img),
        }
    }
}
