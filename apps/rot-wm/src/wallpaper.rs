use std::collections::HashMap;
use std::path::Path;

use rot_codec::Frame;
use rot_theme::Rgba;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::utils::Transform;
use tracing::warn;

use crate::config::{Background, Fit};
use crate::theme::Color;

const SOURCE_MAX_PIXELS: u64 = 1 << 26;
const OPAQUE: u32 = 255;

struct Scaled {
    size: (u32, u32),
    buffer: MemoryRenderBuffer,
}

#[derive(Default)]
pub struct Wallpaper {
    spec: Option<(String, Fit, Option<String>)>,
    theme: Color,
    source: Option<Frame>,
    fit: Fit,
    color: Option<Rgba>,
    scaled: HashMap<String, Scaled>,
}

fn load(path: &str) -> Option<Frame> {
    if path.is_empty() {
        return None;
    }
    let mut decoded = match rot_codec::decode_path_still(Path::new(path), SOURCE_MAX_PIXELS) {
        Ok(d) => d,
        Err(e) => {
            warn!(path, error = %format!("{e:#}"), "wallpaper not loaded");
            return None;
        }
    };
    decoded.normalize();
    decoded.frames.into_iter().next()
}

fn byte(v: f32) -> u8 {
    rot_base::round_step(f64::from(v) * 255.0, 1.0).clamp(0.0, 255.0) as u8
}

fn over(dst: &mut [u8; 4], src: &[u8; 4]) {
    let a = u32::from(src[3]);
    for (d, s) in dst.iter_mut().zip(src).take(3) {
        *d = ((u32::from(*s) * a + u32::from(*d) * (OPAQUE - a) + OPAQUE / 2) / OPAQUE) as u8;
    }
}

fn blit(canvas: &mut [u8], size: (usize, usize), frame: &Frame, at: (i64, i64)) {
    let (cw, ch) = size;
    let fw = frame.w as usize;
    let x0 = at.0.max(0);
    let x1 = (at.0 + fw as i64).min(cw as i64);
    if x1 <= x0 || fw == 0 {
        return;
    }
    let skip = (x0 - at.0) as usize;
    let n = (x1 - x0) as usize;
    for (row, src) in frame.rgba.chunks_exact(fw * 4).enumerate() {
        let y = at.1 + row as i64;
        if y < 0 || y >= ch as i64 {
            continue;
        }
        let start = (y as usize * cw + x0 as usize) * 4;
        let (Some(dst), Some(src)) = (
            canvas.get_mut(start..start + n * 4),
            src.get(skip * 4..(skip + n) * 4),
        ) else {
            continue;
        };
        for (d, s) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            over(d, s);
        }
    }
}

fn scaled_to(frame: &Frame, k: f64) -> Frame {
    let dim = |v: u32| rot_base::round_step(f64::from(v) * k, 1.0).max(1.0) as u32;
    rot_codec::scale(frame, dim(frame.w), dim(frame.h))
}

fn centred(canvas: (usize, usize), frame: &Frame) -> (i64, i64) {
    (
        (canvas.0 as i64 - i64::from(frame.w)) / 2,
        (canvas.1 as i64 - i64::from(frame.h)) / 2,
    )
}

fn compose(source: &Frame, fit: Fit, size: (u32, u32), ground: [u8; 4]) -> Vec<u8> {
    let (cw, ch) = (size.0 as usize, size.1 as usize);
    let mut canvas: Vec<u8> = ground.iter().copied().cycle().take(cw * ch * 4).collect();
    let (kx, ky) = (
        f64::from(size.0) / f64::from(source.w),
        f64::from(size.1) / f64::from(source.h),
    );
    match fit {
        Fit::Fill | Fit::Fit => {
            let k = if fit == Fit::Fill {
                kx.max(ky)
            } else {
                kx.min(ky)
            };
            let frame = scaled_to(source, k);
            let at = centred((cw, ch), &frame);
            blit(&mut canvas, (cw, ch), &frame, at);
        }
        Fit::Center => blit(&mut canvas, (cw, ch), source, centred((cw, ch), source)),
        Fit::Tile => {
            let (tw, th) = (source.w.max(1) as usize, source.h.max(1) as usize);
            for y in (0..ch).step_by(th) {
                for x in (0..cw).step_by(tw) {
                    blit(&mut canvas, (cw, ch), source, (x as i64, y as i64));
                }
            }
        }
    }
    canvas
}

impl Wallpaper {
    pub fn new(bg: &Background, theme: Color) -> Wallpaper {
        let mut w = Wallpaper::default();
        w.update(bg, theme);
        w
    }

    pub fn update(&mut self, bg: &Background, theme: Color) -> bool {
        let color = (bg.color != "theme")
            .then(|| Rgba::parse(&bg.color).ok())
            .flatten();
        let spec = (bg.image.clone(), bg.fit, color.map(|c| c.hex()));
        if self.spec.as_ref() == Some(&spec) && self.theme == theme {
            return false;
        }
        let same_image = self.spec.as_ref().is_some_and(|s| s.0 == bg.image);
        if !same_image {
            self.source = load(&bg.image);
        }
        self.spec = Some(spec);
        self.theme = theme;
        self.fit = bg.fit;
        self.color = color;
        self.scaled.clear();
        true
    }

    pub fn solid(&self) -> Color {
        match self.color {
            Some(c) => [
                f32::from(c.r) / 255.0,
                f32::from(c.g) / 255.0,
                f32::from(c.b) / 255.0,
                1.0,
            ],
            None => self.theme,
        }
    }

    pub fn buffer(&mut self, output: &str, size: (u32, u32)) -> Option<MemoryRenderBuffer> {
        let source = self.source.as_ref()?;
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        if let Some(s) = self.scaled.get(output)
            && s.size == size
        {
            return Some(s.buffer.clone());
        }
        let ground = {
            let c = self.solid();
            [byte(c[0]), byte(c[1]), byte(c[2]), 255]
        };
        let pixels = compose(source, self.fit, size, ground);
        let buffer = MemoryRenderBuffer::from_slice(
            &pixels,
            Fourcc::Abgr8888,
            (size.0 as i32, size.1 as i32),
            1,
            Transform::Normal,
            None,
        );
        self.scaled.insert(
            output.to_string(),
            Scaled {
                size,
                buffer: buffer.clone(),
            },
        );
        Some(buffer)
    }

    pub fn forget(&mut self, output: &str) {
        self.scaled.remove(output);
    }
}
