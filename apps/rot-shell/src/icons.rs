//! Tray icons: choosing among the sizes an item offers, converting its
//! ARGB32 pixmaps, decoding PNG files and scaling to the bar. Named icons
//! are found by `rot_desktop::icons` (the theme from `rot.toml
//! [appearance] icon_theme`).
//!
//! ROT-GAP(shell-tray-svg-icons): themed icons that exist only as SVG are
//! not shown; no SVG renderer is in the dependency tree and the tray is
//! not worth adding one.

use std::path::Path;

/// One pixmap as an item sends it: ARGB32 in network byte order
/// (`A R G B` per pixel, not premultiplied).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixmap {
    pub w: u32,
    pub h: u32,
    pub argb: Vec<u8>,
}

/// A decoded image: premultiplied RGBA, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

fn mul255(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

/// The pixmap closest to `target` pixels (by its larger side); a tie goes
/// to the larger one, which scales down better. Broken pixmaps (wrong
/// byte count, zero size) are skipped.
pub fn pick_pixmap(pixmaps: &[Pixmap], target: u32) -> Option<&Pixmap> {
    pixmaps
        .iter()
        .filter(|p| {
            p.w > 0 && p.h > 0 && p.argb.len() as u64 == u64::from(p.w) * u64::from(p.h) * 4
        })
        .min_by_key(|p| {
            let side = p.w.max(p.h);
            (side.abs_diff(target), u32::MAX - side)
        })
}

impl Pixmap {
    /// ARGB (straight alpha) to premultiplied RGBA.
    pub fn to_image(&self) -> Image {
        let mut rgba = Vec::with_capacity(self.argb.len());
        for px in self.argb.as_chunks::<4>().0.iter() {
            let a = u32::from(px[0]);
            rgba.extend_from_slice(&[
                mul255(u32::from(px[1]), a) as u8,
                mul255(u32::from(px[2]), a) as u8,
                mul255(u32::from(px[3]), a) as u8,
                a as u8,
            ]);
        }
        Image {
            w: self.w,
            h: self.h,
            rgba,
        }
    }
}

impl Image {
    /// Fit into a `size` x `size` square (aspect kept, centred) by box
    /// averaging; transparent around.
    pub fn fit(&self, size: u32) -> Image {
        let mut out = vec![0u8; (size * size * 4) as usize];
        if self.w == 0 || self.h == 0 || size == 0 {
            return Image {
                w: size,
                h: size,
                rgba: out,
            };
        }
        let k = f64::from(size) / f64::from(self.w.max(self.h));
        let (dw, dh) = (
            ((f64::from(self.w) * k).round() as u32).clamp(1, size),
            ((f64::from(self.h) * k).round() as u32).clamp(1, size),
        );
        let (ox, oy) = ((size - dw) / 2, (size - dh) / 2);
        for y in 0..dh {
            let (y0, y1) = span(y, dh, self.h);
            for x in 0..dw {
                let (x0, x1) = span(x, dw, self.w);
                let mut acc = [0u32; 4];
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let i = ((sy * self.w + sx) * 4) as usize;
                        for (c, a) in acc.iter_mut().enumerate() {
                            *a += u32::from(self.rgba[i + c]);
                        }
                    }
                }
                let n = (y1 - y0) * (x1 - x0);
                let o = (((oy + y) * size + ox + x) * 4) as usize;
                for (c, a) in acc.iter().enumerate() {
                    out[o + c] = ((a + n / 2) / n) as u8;
                }
            }
        }
        Image {
            w: size,
            h: size,
            rgba: out,
        }
    }
}

/// The source range covered by destination pixel `i` of `dst`.
fn span(i: u32, dst: u32, src: u32) -> (u32, u32) {
    let a = (u64::from(i) * u64::from(src) / u64::from(dst)) as u32;
    let b = ((u64::from(i + 1) * u64::from(src)).div_ceil(u64::from(dst)) as u32).clamp(a + 1, src);
    (a.min(src - 1), b)
}

/// Decode a PNG file to premultiplied RGBA.
pub fn load_png(path: &Path) -> Option<Image> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let mut argb = Vec::with_capacity((info.width * info.height * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for p in data.as_chunks::<4>().0.iter() {
                argb.extend_from_slice(&[p[3], p[0], p[1], p[2]]);
            }
        }
        png::ColorType::Rgb => {
            for p in data.as_chunks::<3>().0.iter() {
                argb.extend_from_slice(&[255, p[0], p[1], p[2]]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for p in data.as_chunks::<2>().0.iter() {
                argb.extend_from_slice(&[p[1], p[0], p[0], p[0]]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in data {
                argb.extend_from_slice(&[255, g, g, g]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some(
        Pixmap {
            w: info.width,
            h: info.height,
            argb,
        }
        .to_image(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pm(side: u32) -> Pixmap {
        Pixmap {
            w: side,
            h: side,
            argb: vec![255; (side * side * 4) as usize],
        }
    }

    #[test]
    fn the_closest_pixmap_wins_and_ties_go_larger() {
        let all = [pm(16), pm(24), pm(48)];
        assert_eq!(pick_pixmap(&all, 22).unwrap().w, 24);
        assert_eq!(pick_pixmap(&all, 40).unwrap().w, 48);
        assert_eq!(pick_pixmap(&all, 4).unwrap().w, 16);
        assert_eq!(
            pick_pixmap(&all, 20).unwrap().w,
            24,
            "20 is 4 from 16 and 24"
        );
        let broken = Pixmap {
            w: 8,
            h: 8,
            argb: vec![0; 3],
        };
        assert_eq!(pick_pixmap(&[broken, pm(32)], 8).unwrap().w, 32);
        assert!(pick_pixmap(&[], 8).is_none());
    }

    #[test]
    fn argb_becomes_premultiplied_rgba() {
        let p = Pixmap {
            w: 2,
            h: 1,
            // opaque red; half-transparent white (straight alpha)
            argb: vec![255, 255, 0, 0, 128, 255, 255, 255],
        };
        let i = p.to_image();
        assert_eq!(i.rgba, [255, 0, 0, 255, 128, 128, 128, 128]);
    }

    #[test]
    fn fitting_keeps_aspect_and_centres() {
        let wide = Image {
            w: 4,
            h: 2,
            rgba: [10, 20, 30, 255].repeat(8),
        };
        let f = wide.fit(8);
        assert_eq!((f.w, f.h), (8, 8));
        let px = |x: usize, y: usize| &f.rgba[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
        assert_eq!(px(0, 0), [0, 0, 0, 0], "letterboxed above");
        assert_eq!(px(0, 4), [10, 20, 30, 255]);
        assert_eq!(px(7, 3), [10, 20, 30, 255]);
        assert_eq!(px(0, 7), [0, 0, 0, 0]);
    }
}
