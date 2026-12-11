use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rot_codec::{EncodeOptions, Format, Frame};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::marks::{self, Mark};

pub const ROTATE_RIGHT: u8 = 6;
pub const ROTATE_LEFT: u8 = 8;
pub const ROTATE_HALF: u8 = 3;
pub const FLIP_H: u8 = 2;
pub const FLIP_V: u8 = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Orient(u8),
    Crop { x: u32, y: u32, w: u32, h: u32 },
    Resize { w: u32, h: u32 },
    Adjust(Adjust),
    Effect(Effect),
    Straighten(i32),
    Annotate(Arc<[Mark]>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adjust {
    pub brightness: i8,
    pub contrast: i8,
    pub saturation: i8,
    pub sharpen: u8,
    pub denoise: u8,
}

impl Adjust {
    pub fn is_neutral(self) -> bool {
        self == Adjust::default()
    }

    fn curve(self) -> [u8; 256] {
        let gain = 1.0 + f32::from(self.contrast) / 100.0;
        let shift = f32::from(self.brightness) * 2.55;
        let mut table = [0u8; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let v = (i as f32 - 127.5) * gain + 127.5 + shift;
            *slot = (v + 0.5).clamp(0.0, 255.0) as u8;
        }
        table
    }

    fn apply(self, f: &mut Frame) {
        self.tone(&mut f.rgba);
        if self.denoise > 0 {
            blend_blur(f, f32::from(self.denoise) / 100.0, false);
        }
        if self.sharpen > 0 {
            blend_blur(f, f32::from(self.sharpen) / 50.0, true);
        }
    }

    fn tone(self, rgba: &mut [u8]) {
        let curve = self.curve();
        let sat = 1.0 + f32::from(self.saturation) / 100.0;
        for [r, g, b, _] in rgba.as_chunks_mut::<4>().0 {
            let (fr, fg, fb) = (f32::from(*r), f32::from(*g), f32::from(*b));
            let luma = 0.2126 * fr + 0.7152 * fg + 0.0722 * fb;
            let mix = |c: f32| (luma + (c - luma) * sat + 0.5).clamp(0.0, 255.0) as u8;
            let lookup = |c: u8| curve.get(usize::from(c)).copied().unwrap_or(c);
            *r = lookup(mix(fr));
            *g = lookup(mix(fg));
            *b = lookup(mix(fb));
        }
    }
}

fn blend_blur(f: &mut Frame, amount: f32, unsharp: bool) {
    let (w, h) = (f.w as usize, f.h as usize);
    let src = f.rgba.clone();
    let at = |x: isize, y: isize, c: usize| -> f32 {
        let xi = x.clamp(0, w as isize - 1) as usize;
        let yi = y.clamp(0, h as isize - 1) as usize;
        src.get((yi * w + xi) * 4 + c).map_or(0.0, |v| f32::from(*v))
    };
    for (i, px) in f.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i % w) as isize, (i / w) as isize);
        for (c, v) in px.iter_mut().take(3).enumerate() {
            let mut sum = 0.0;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    sum += at(x + dx, y + dy, c);
                }
            }
            let blur = sum / 9.0;
            let own = f32::from(*v);
            let out = if unsharp {
                own + (own - blur) * amount
            } else {
                own + (blur - own) * amount.min(1.0)
            };
            *v = (out + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Grayscale,
    Sepia,
    Invert,
}

impl Effect {
    fn apply(self, rgba: &mut [u8]) {
        for [r, g, b, _] in rgba.as_chunks_mut::<4>().0 {
            let (fr, fg, fb) = (f32::from(*r), f32::from(*g), f32::from(*b));
            match self {
                Effect::Invert => {
                    *r = 255 - *r;
                    *g = 255 - *g;
                    *b = 255 - *b;
                }
                Effect::Grayscale => {
                    let y = (0.2126 * fr + 0.7152 * fg + 0.0722 * fb + 0.5) as u8;
                    (*r, *g, *b) = (y, y, y);
                }
                Effect::Sepia => {
                    let mix =
                        |a: f32, b: f32, c: f32| (a * fr + b * fg + c * fb + 0.5).min(255.0) as u8;
                    (*r, *g, *b) = (
                        mix(0.393, 0.769, 0.189),
                        mix(0.349, 0.686, 0.168),
                        mix(0.272, 0.534, 0.131),
                    );
                }
            }
        }
    }

    fn label(self) -> &'static str {
        match self {
            Effect::Grayscale => "Grayscale",
            Effect::Sepia => "Sepia",
            Effect::Invert => "Invert colours",
        }
    }
}

impl Op {
    pub fn label(&self) -> &'static str {
        match self {
            Op::Orient(ROTATE_RIGHT) => "Rotate right",
            Op::Orient(ROTATE_LEFT) => "Rotate left",
            Op::Orient(ROTATE_HALF) => "Rotate 180\u{b0}",
            Op::Orient(FLIP_H) => "Flip horizontally",
            Op::Orient(_) => "Flip vertically",
            Op::Crop { .. } => "Crop",
            Op::Resize { .. } => "Resize",
            Op::Adjust(_) => "Adjust colours",
            Op::Effect(t) => t.label(),
            Op::Straighten(_) => "Straighten",
            Op::Annotate(_) => "Annotate",
        }
    }
}

pub fn apply(f: &Frame, op: &Op) -> Result<Frame> {
    match *op {
        Op::Orient(o) => {
            let mut out = f.clone();
            rot_codec::orient(&mut out, o);
            Ok(out)
        }
        Op::Resize { w, h } => {
            if w == 0 || h == 0 || u64::from(w) * u64::from(h) > rot_codec::SOURCE_MAX_PIXELS {
                bail!("{w}\u{d7}{h} is not a size Image can produce");
            }
            Ok(rot_codec::scale(f, w, h))
        }
        Op::Adjust(a) => {
            let mut out = f.clone();
            a.apply(&mut out);
            Ok(out)
        }
        Op::Effect(t) => {
            let mut out = f.clone();
            t.apply(&mut out.rgba);
            Ok(out)
        }
        Op::Straighten(centi) => rot_codec::rotate_by(f, centi as f32 / 100.0),
        Op::Annotate(ref marks) => {
            let mut out = f.clone();
            marks::flatten(&mut out, marks);
            Ok(out)
        }
        Op::Crop { x, y, w, h } => {
            if w == 0 || h == 0 || x.saturating_add(w) > f.w || y.saturating_add(h) > f.h {
                bail!("the selection is outside the image");
            }
            let stride = f.w as usize * 4;
            let mut out = Vec::with_capacity(w as usize * h as usize * 4);
            for row in y..y + h {
                let start = row as usize * stride + x as usize * 4;
                let line = f
                    .rgba
                    .get(start..start + w as usize * 4)
                    .context("the selection is outside the image")?;
                out.extend_from_slice(line);
            }
            Frame::new(w, h, out).context("the cropped pixels do not fit")
        }
    }
}

#[derive(Clone)]
pub struct State {
    pub frame: Arc<Frame>,
    pub overlay: Arc<[Mark]>,
}

impl State {
    pub fn new(frame: Arc<Frame>) -> State {
        State {
            frame,
            overlay: Arc::from(Vec::new()),
        }
    }

    pub fn flattened(&self) -> Arc<Frame> {
        if self.overlay.is_empty() {
            return self.frame.clone();
        }
        let mut out = (*self.frame).clone();
        marks::flatten(&mut out, &self.overlay);
        Arc::new(out)
    }

    pub fn step(&self, op: &Op) -> Result<State> {
        match op {
            Op::Annotate(set) => Ok(State {
                frame: self.frame.clone(),
                overlay: set.clone(),
            }),
            _ => Ok(State::new(Arc::new(apply(&self.flattened(), op)?))),
        }
    }
}

pub fn overlay_after(ops: &[Op]) -> Arc<[Mark]> {
    match ops.last() {
        Some(Op::Annotate(m)) => m.clone(),
        _ => Arc::from(Vec::new()),
    }
}

pub fn replay(original: &Arc<Frame>, ops: &[Op]) -> Result<State> {
    let mut cur = State::new(original.clone());
    for op in ops {
        cur = cur.step(op)?;
    }
    Ok(cur)
}

pub struct Session {
    pub path: PathBuf,
    pub original: Arc<Frame>,
    pub current: Arc<Frame>,
    pub overlay: Arc<[Mark]>,
    pub history: rot_core::undo::Undo<Op>,
}

impl Session {
    pub fn new(path: PathBuf, frame: Frame) -> Session {
        let frame = Arc::new(frame);
        Session {
            path,
            original: frame.clone(),
            current: frame,
            overlay: Arc::from(Vec::new()),
            history: rot_core::undo::Undo::default(),
        }
    }

    pub fn state(&self) -> State {
        State {
            frame: self.current.clone(),
            overlay: self.overlay.clone(),
        }
    }

pub fn dirty(&self) -> bool {
        self.history.can_undo()
    }

    pub fn summary(&self) -> String {
        let mut names: Vec<&str> = Vec::new();
        for op in self.history.done() {
            let l = op.label();
            if !names.contains(&l) {
                names.push(l);
            }
        }
        names.join(", ")
    }
}

pub fn target_format(path: &Path) -> Result<Format> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    Format::from_extension(ext).with_context(|| {
        format!(
            "Image cannot write .{ext} files. Save As PNG, JPEG, WebP, TIFF, BMP, GIF, QOI, TGA or PNM instead."
        )
    })
}

pub fn encode(path: &Path, f: &Frame, quality: u8) -> Result<Vec<u8>> {
    let format = target_format(path)?;
    let opts = EncodeOptions {
        quality,
        ..EncodeOptions::default()
    };
    rot_codec::encode(format, &f.rgba, f.w, f.h, &opts)
}

fn is_jpeg(path: &Path) -> bool {
    matches!(target_format(path), Ok(Format::Jpeg))
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

pub fn lossless(source: &Path, target: &Path, ops: &[Op]) -> bool {
    !ops.is_empty()
        && ops.iter().all(|o| matches!(o, Op::Orient(_)))
        && is_jpeg(source)
        && is_jpeg(target)
}

fn transform_args(o: u8) -> &'static [&'static str] {
    match o {
        2 => &["-flip", "horizontal"],
        3 => &["-rotate", "180"],
        4 => &["-flip", "vertical"],
        5 => &["-transpose"],
        6 => &["-rotate", "90"],
        7 => &["-transverse"],
        8 => &["-rotate", "270"],
        _ => &[],
    }
}

fn save_lossless(source: &Path, target: &Path, ops: &[Op]) -> Result<Vec<u8>> {
    let head = rot_sys::fsutil::read_bytes_capped(source, rot_codec::FILE_MAX_BYTES)
        .with_context(|| format!("reading {}", source.display()))?;
    let total = ops
        .iter()
        .fold(rot_codec::exif_orientation(&head), |t, op| match op {
            Op::Orient(o) => rot_codec::compose_orient(t, *o),
            _ => t,
        });
    let mut out = Cmd::tool("jpegtran")?
        .args(["-copy", "all", "-trim"])
        .args(transform_args(total))
        .arg(source)
        .capture(&CancelToken::new())
        .with_context(|| format!("transforming {}", target.display()))?;
    if !out.success() {
        bail!("{}", out.describe_failure("jpegtran"));
    }
    let mut bytes = std::mem::take(&mut *out.stdout);
    rot_codec::clear_exif_orientation(&mut bytes);
    Ok(bytes)
}

pub fn save(source: &Path, path: &Path, ops: &[Op], f: &Frame, quality: u8) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let bytes = if lossless(source, path, ops) {
        save_lossless(source, path, ops)?
    } else {
        encode(path, f, quality)?
    };
    let mode = std::fs::metadata(path).map_or(0o644, |m| m.mode() & 0o777);
    rot_sys::fsutil::atomic_write(path, &bytes, mode)
        .with_context(|| format!("writing {}", path.display()))
}

pub fn png_bytes(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    rot_codec::encode(Format::Png, rgba, w, h, &EncodeOptions::default()).unwrap_or_default()
}
