use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rot_codec::{EncodeOptions, Format, Frame};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

pub const ROTATE_RIGHT: u8 = 6;
pub const ROTATE_LEFT: u8 = 8;
pub const ROTATE_HALF: u8 = 3;
pub const FLIP_H: u8 = 2;
pub const FLIP_V: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Orient(u8),
    Crop { x: u32, y: u32, w: u32, h: u32 },
    Resize { w: u32, h: u32 },
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Orient(ROTATE_RIGHT) => "Rotate right",
            Op::Orient(ROTATE_LEFT) => "Rotate left",
            Op::Orient(ROTATE_HALF) => "Rotate 180\u{b0}",
            Op::Orient(FLIP_H) => "Flip horizontally",
            Op::Orient(_) => "Flip vertically",
            Op::Crop { .. } => "Crop",
            Op::Resize { .. } => "Resize",
        }
    }
}

pub fn apply(f: &Frame, op: Op) -> Result<Frame> {
    match op {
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

pub fn replay(original: &Frame, ops: &[Op]) -> Result<Frame> {
    let mut cur = original.clone();
    for op in ops {
        cur = apply(&cur, *op)?;
    }
    Ok(cur)
}

pub struct Session {
    pub path: PathBuf,
    pub original: Arc<Frame>,
    pub current: Arc<Frame>,
    pub history: rot_core::undo::Undo<Op>,
}

impl Session {
    pub fn new(path: PathBuf, frame: Frame) -> Session {
        let frame = Arc::new(frame);
        Session {
            path,
            original: frame.clone(),
            current: frame,
            history: rot_core::undo::Undo::default(),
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
