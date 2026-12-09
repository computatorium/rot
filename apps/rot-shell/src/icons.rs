//! Tray icons: choosing among the sizes an item offers, converting its
//! ARGB32 pixmaps, finding named icons in the icon themes (freedesktop
//! icon theme specification, PNG only) and scaling to the bar.
//!
//! ROT-GAP(shell-tray-svg-icons): themed icons that exist only as SVG are
//! not shown; no SVG renderer is in the dependency tree and the tray is
//! not worth adding one.

use std::path::{Path, PathBuf};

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

// ── icon themes ─────────────────────────────────────────────────────────

/// One directory of a theme (`index.theme`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dir {
    name: String,
    size: i32,
    scale: i32,
    kind: Kind,
    min: i32,
    max: i32,
    threshold: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Fixed,
    Scalable,
    Threshold,
}

impl Dir {
    /// How far the directory's sizes are from `size` pixels
    /// (specification: DirectorySizeDistance).
    fn distance(&self, size: i32) -> i32 {
        let want = size;
        let s = self.size * self.scale;
        match self.kind {
            Kind::Fixed => (s - want).abs(),
            Kind::Scalable => {
                let (lo, hi) = (self.min * self.scale, self.max * self.scale);
                if want < lo {
                    lo - want
                } else if want > hi {
                    want - hi
                } else {
                    0
                }
            }
            Kind::Threshold => {
                let (lo, hi) = (
                    (self.size - self.threshold) * self.scale,
                    (self.size + self.threshold) * self.scale,
                );
                if want < lo {
                    lo - want
                } else if want > hi {
                    want - hi
                } else {
                    0
                }
            }
        }
    }
}

/// `Inherits` and the directories of an `index.theme`.
fn parse_index(text: &str) -> (Vec<String>, Vec<Dir>) {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.to_string(), Vec::new()));
        } else if let Some((k, v)) = line.split_once('=')
            && let Some(s) = sections.last_mut()
        {
            s.1.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let get =
        |s: &[(String, String)], k: &str| s.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let list = |v: Option<String>| -> Vec<String> {
        v.map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
    };
    let Some((_, main)) = sections.iter().find(|(n, _)| n == "Icon Theme") else {
        return (Vec::new(), Vec::new());
    };
    let inherits = list(get(main, "Inherits"));
    let mut dirs = Vec::new();
    for name in list(get(main, "Directories")) {
        let Some((_, s)) = sections.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        let num = |k: &str| get(s, k).and_then(|v| v.parse::<i32>().ok());
        let Some(size) = num("Size") else { continue };
        dirs.push(Dir {
            kind: match get(s, "Type").as_deref() {
                Some("Fixed") => Kind::Fixed,
                Some("Scalable") => Kind::Scalable,
                _ => Kind::Threshold,
            },
            scale: num("Scale").unwrap_or(1).max(1),
            min: num("MinSize").unwrap_or(size),
            max: num("MaxSize").unwrap_or(size),
            threshold: num("Threshold").unwrap_or(2),
            name,
            size,
        });
    }
    (inherits, dirs)
}

/// The icon base directories: `$XDG_DATA_HOME/icons`, `~/.icons`,
/// `$XDG_DATA_DIRS/icons`.
pub fn base_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        Some(d) => v.push(PathBuf::from(d).join("icons")),
        None => v.extend(home.iter().map(|h| h.join(".local/share/icons"))),
    }
    v.extend(home.iter().map(|h| h.join(".icons")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    v.extend(
        dirs.split(':')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d).join("icons")),
    );
    v
}

/// The best PNG for `name` at `size` pixels, searching in this order:
/// an absolute `name`; the item's own `theme_path` (flat, then as a
/// theme base directory); the configured `theme` and what it inherits,
/// then `hicolor`, each in every base directory (nearest directory size
/// first); finally `pixmaps` directories (flat).
pub fn lookup(
    name: &str,
    size: u32,
    theme: &str,
    theme_path: &str,
    bases: &[PathBuf],
    pixmaps: &[PathBuf],
) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        return Path::new(name).is_file().then(|| PathBuf::from(name));
    }
    let file = format!("{name}.png");
    let size = size.max(1) as i32;
    if !theme_path.is_empty() {
        let p = Path::new(theme_path).join(&file);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if !theme_path.is_empty() {
        roots.push(PathBuf::from(theme_path));
    }
    roots.extend(bases.iter().cloned());

    let mut seen: Vec<String> = Vec::new();
    let mut queue: Vec<String> = vec![theme.to_string()];
    while !queue.is_empty() {
        let t = queue.remove(0);
        if t.is_empty() || seen.contains(&t) {
            continue;
        }
        seen.push(t.clone());
        let mut inherits = Vec::new();
        let mut best: Option<(i32, PathBuf)> = None;
        for base in &roots {
            let dir = base.join(&t);
            let Ok(text) = std::fs::read_to_string(dir.join("index.theme")) else {
                continue;
            };
            let (inh, dirs) = parse_index(&text);
            inherits.extend(inh);
            for d in dirs {
                let p = dir.join(&d.name).join(&file);
                let dist = d.distance(size);
                if best.as_ref().is_none_or(|(b, _)| dist < *b) && p.is_file() {
                    best = Some((dist, p));
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
        queue.extend(inherits);
        // `hicolor` is always the last resort.
        if queue.is_empty() && !seen.iter().any(|s| s == "hicolor") {
            queue.push("hicolor".into());
        }
    }
    pixmaps.iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use std::fs;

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

    fn theme(root: &Path, name: &str, index: &str, files: &[&str]) {
        let d = root.join(name);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("index.theme"), index).unwrap();
        for f in files {
            let p = d.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"png").unwrap();
        }
    }

    const MAIN: &str = "[Icon Theme]\nName=Main\nInherits=Parent\nDirectories=16x16/apps,48x48/apps,scalable/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n\n[48x48/apps]\nSize=48\nType=Fixed\n\n[scalable/apps]\nSize=64\nMinSize=8\nMaxSize=512\nType=Scalable\n";
    const PARENT: &str =
        "[Icon Theme]\nDirectories=22x22/apps\n\n[22x22/apps]\nSize=22\nType=Fixed\n";
    const HICOLOR: &str =
        "[Icon Theme]\nDirectories=32x32/apps\n\n[32x32/apps]\nSize=32\nType=Fixed\n";

    #[test]
    fn icon_lookup_order() {
        let tmp = std::env::temp_dir().join(format!("rot-shell-icons-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let (a, b, pix) = (tmp.join("a"), tmp.join("b"), tmp.join("pixmaps"));
        theme(
            &a,
            "Main",
            MAIN,
            &[
                "16x16/apps/one.png",
                "48x48/apps/one.png",
                "16x16/apps/small.png",
            ],
        );
        theme(
            &b,
            "Parent",
            PARENT,
            &["22x22/apps/inherited.png", "22x22/apps/one.png"],
        );
        theme(
            &b,
            "hicolor",
            HICOLOR,
            &["32x32/apps/fallback.png", "32x32/apps/one.png"],
        );
        fs::create_dir_all(&pix).unwrap();
        fs::write(pix.join("flat.png"), b"png").unwrap();
        let bases = [a.clone(), b.clone()];
        let find = |n: &str, s: u32, tp: &str| {
            lookup(n, s, "Main", tp, &bases, std::slice::from_ref(&pix))
        };
        let rel = |p: Option<PathBuf>| p.map(|p| p.strip_prefix(&tmp).unwrap().to_path_buf());

        // The configured theme first, nearest size.
        assert_eq!(
            rel(find("one", 20, "")),
            Some("a/Main/16x16/apps/one.png".into())
        );
        assert_eq!(
            rel(find("one", 40, "")),
            Some("a/Main/48x48/apps/one.png".into())
        );
        // Not in Main: its parent, then hicolor, then pixmaps.
        assert_eq!(
            rel(find("inherited", 22, "")),
            Some("b/Parent/22x22/apps/inherited.png".into())
        );
        assert_eq!(
            rel(find("fallback", 22, "")),
            Some("b/hicolor/32x32/apps/fallback.png".into())
        );
        assert_eq!(rel(find("flat", 22, "")), Some("pixmaps/flat.png".into()));
        assert_eq!(find("missing", 22, ""), None);
        // The item's own directory beats every theme.
        fs::write(pix.join("one.png"), b"png").unwrap();
        let own = pix.to_string_lossy().into_owned();
        assert_eq!(rel(find("one", 20, &own)), Some("pixmaps/one.png".into()));
        // Absolute names are used as they are.
        let abs = pix.join("flat.png");
        assert_eq!(
            lookup(&abs.to_string_lossy(), 22, "Main", "", &bases, &[]),
            Some(abs)
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn size_distance_follows_the_directory_type() {
        let (_, dirs) = parse_index(MAIN);
        assert_eq!(dirs.len(), 3);
        assert_eq!(dirs[0].distance(20), 4);
        assert_eq!(dirs[2].distance(20), 0, "scalable range contains it");
        assert_eq!(dirs[2].distance(600), 88);
    }
}
