use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_codec::Frame;
use rot_core::{fmt, usage};
use rot_desktop::thumbs::{self, Size};
use serde::Serialize;

use crate::edit::{self, Op};

pub const USAGE: &str = "\
Usage: rot-image [OPTIONS] [FILE | FOLDER]...
       rot-image info FILE... [--json]
       rot-image convert IN OUT [--resize WxH|N%] [--rotate 90|180|270] [--flip h|v] [--quality N]
       rot-image thumbnail FILE...

View pictures. A file opens with its folder as the browsing set; several files
open as one set; a folder opens its pictures.

Options:
  -f, --fullscreen    Start fullscreen.
  -s, --slideshow     Start a slideshow.
  --preferences [KEY] Open Preferences, at KEY if given.
  --version           Show the version.
  -h, --help          Show this help.

Subcommands run without a window:
  info        Print size, format and EXIF of each file (--json for machines).
  convert     Re-encode IN as OUT (the format follows OUT's extension).
  thumbnail   Fill the shared thumbnail cache for the files.

Keys: Right/Space next, Left/Backspace previous, Home/End first/last, g random,
+/- zoom, f fit, 1 actual size, w fit width, F11 fullscreen, F5 slideshow,
F4 filmstrip, F9 info, Enter thumbnail browser, h/v flip, Ctrl+Left/Right
rotate, c crop, Shift+R resize, Ctrl+S save, Ctrl+Shift+S save as, Delete
trash, F2 rename, Ctrl+C copy image, Ctrl+Shift+C copy path, Ctrl+O open.
Every key is rebindable in the [keys] table of ~/.config/rot/image.toml and
applies while Image runs.";

#[derive(Serialize)]
struct Info {
    path: String,
    format: String,
    width: u32,
    height: u32,
    frames: usize,
    bytes: u64,
    exif: Vec<(String, String)>,
}

fn describe(path: &Path) -> Result<Info> {
    let bytes = rot_sys::fsutil::read_bytes_capped(path, rot_codec::FILE_MAX_BYTES)
        .with_context(|| format!("reading {}", path.display()))?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut d = rot_codec::decode(&bytes, ext, rot_codec::SOURCE_MAX_PIXELS)
        .with_context(|| format!("decoding {}", path.display()))?;
    d.normalize();
    let first = d.frames.first();
    Ok(Info {
        path: path.display().to_string(),
        format: if ext.is_empty() {
            "unknown".into()
        } else {
            ext.to_ascii_lowercase()
        },
        width: first.map_or(0, |f| f.w),
        height: first.map_or(0, |f| f.h),
        frames: d.frames.len(),
        bytes: bytes.len() as u64,
        exif: rot_codec::exif_fields(&bytes),
    })
}

fn info(args: Vec<String>) -> Result<()> {
    let json = args.iter().any(|a| a == "--json");
    let files: Vec<&String> = args.iter().filter(|a| *a != "--json").collect();
    if files.is_empty() {
        usage!("info needs at least one file");
    }
    let mut all = Vec::new();
    for f in files {
        all.push(describe(Path::new(f))?);
    }
    rot_core::cli::emit(json, &all, |all| {
        for i in all {
            println!("{}", i.path);
            let mut rows = vec![
                ("Format".to_string(), i.format.clone()),
                ("Size".to_string(), format!("{}\u{d7}{}", i.width, i.height)),
                ("Frames".to_string(), i.frames.to_string()),
                ("File size".to_string(), fmt::bytes(i.bytes)),
            ];
            rows.extend(i.exif.iter().cloned());
            print!("{}", fmt::kv(&rows));
        }
    })
}

fn parse_resize(spec: &str, w: u32, h: u32) -> Result<(u32, u32)> {
    if let Some(p) = spec.strip_suffix('%') {
        let p: f64 = p.parse().context("--resize N% needs a number")?;
        if p <= 0.0 {
            usage!("--resize percentage must be above zero");
        }
        let scale = |v: u32| ((f64::from(v) * p / 100.0) as u32).max(1);
        return Ok((scale(w), scale(h)));
    }
    match spec.split_once(['x', 'X']) {
        Some((a, b)) => Ok((
            a.parse().context("--resize WxH needs two numbers")?,
            b.parse().context("--resize WxH needs two numbers")?,
        )),
        None => usage!("--resize takes WxH or N%"),
    }
}

fn convert(args: Vec<String>) -> Result<()> {
    let mut files: Vec<PathBuf> = Vec::new();
    let (mut resize, mut rotate, mut flip, mut quality) = (None, None, None, 90u8);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| match it.next() {
            Some(v) => Ok(v),
            None => {
                usage!("{name} needs a value");
            }
        };
        match a.as_str() {
            "--resize" => resize = Some(value("--resize")?),
            "--rotate" => rotate = Some(value("--rotate")?),
            "--flip" => flip = Some(value("--flip")?),
            "--quality" => {
                quality = value("--quality")?
                    .parse()
                    .context("--quality takes a number from 1 to 100")?;
            }
            other if other.starts_with("--") => usage!("unknown option {other}"),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let [input, output] = files.as_slice() else {
        usage!("convert takes exactly an input and an output file");
    };
    let bytes = rot_sys::fsutil::read_bytes_capped(input, rot_codec::FILE_MAX_BYTES)
        .with_context(|| format!("reading {}", input.display()))?;
    let ext = input.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut d = rot_codec::decode(&bytes, ext, rot_codec::SOURCE_MAX_PIXELS)
        .with_context(|| format!("decoding {}", input.display()))?;
    d.normalize();
    let mut f: Frame = d
        .frames
        .into_iter()
        .next()
        .context("the file has no frames")?;
    let mut ops = Vec::new();
    match rotate.as_deref() {
        None => {}
        Some("90") => ops.push(Op::Orient(edit::ROTATE_RIGHT)),
        Some("180") => ops.push(Op::Orient(edit::ROTATE_HALF)),
        Some("270") => ops.push(Op::Orient(edit::ROTATE_LEFT)),
        Some(_) => usage!("--rotate takes 90, 180 or 270"),
    }
    match flip.as_deref() {
        None => {}
        Some("h") => ops.push(Op::Orient(edit::FLIP_H)),
        Some("v") => ops.push(Op::Orient(edit::FLIP_V)),
        Some(_) => usage!("--flip takes h or v"),
    }
    for op in ops {
        f = edit::apply(&f, op)?;
    }
    if let Some(spec) = resize {
        let (w, h) = parse_resize(&spec, f.w, f.h)?;
        f = edit::apply(&f, Op::Resize { w, h })?;
    }
    let data = edit::encode(output, &f, quality.clamp(1, 100))?;
    rot_sys::fsutil::atomic_write(output, &data, 0o644)
        .with_context(|| format!("writing {}", output.display()))?;
    println!("{}", output.display());
    Ok(())
}

fn thumbnail(args: Vec<String>) -> Result<()> {
    if args.is_empty() {
        usage!("thumbnail needs at least one file");
    }
    let mut failed = 0usize;
    for a in &args {
        let path = Path::new(a);
        match thumbs::fetch(path, Size::Normal) {
            Some(_) => println!("{a}"),
            None => {
                failed += 1;
                eprintln!("rot-image: no thumbnail for {a}");
            }
        }
    }
    if failed > 0 {
        anyhow::bail!("{failed} thumbnail(s) could not be made");
    }
    Ok(())
}

pub fn run(sub: &str, args: Vec<String>) -> Option<Result<()>> {
    match sub {
        "info" => Some(info(args)),
        "convert" => Some(convert(args)),
        "thumbnail" => Some(thumbnail(args)),
        _ => None,
    }
}
