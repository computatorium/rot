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
       rot-image convert IN... --to FORMAT [--out-dir DIR] [--name PATTERN] [--force] [--json] [same options]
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
  convert     Re-encode IN as OUT (the format follows OUT's extension), or
              every IN as FORMAT; PATTERN may use {name} and {n}.
  thumbnail   Fill the shared thumbnail cache for the files.";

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

struct Plan {
    resize: Option<String>,
    ops: Vec<Op>,
    quality: u8,
}

impl Plan {
    fn new(
        resize: Option<String>,
        rotate: Option<&str>,
        flip: Option<&str>,
        quality: u8,
    ) -> Result<Plan> {
        let mut ops = Vec::new();
        match rotate {
            None => {}
            Some("90") => ops.push(Op::Orient(edit::ROTATE_RIGHT)),
            Some("180") => ops.push(Op::Orient(edit::ROTATE_HALF)),
            Some("270") => ops.push(Op::Orient(edit::ROTATE_LEFT)),
            Some(_) => usage!("--rotate takes 90, 180 or 270"),
        }
        match flip {
            None => {}
            Some("h") => ops.push(Op::Orient(edit::FLIP_H)),
            Some("v") => ops.push(Op::Orient(edit::FLIP_V)),
            Some(_) => usage!("--flip takes h or v"),
        }
        if let Some(spec) = &resize {
            parse_resize(spec, 1, 1)?;
        }
        Ok(Plan {
            resize,
            ops,
            quality: quality.clamp(1, 100),
        })
    }
}

fn convert_one(input: &Path, output: &Path, plan: &Plan) -> Result<()> {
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
    for op in &plan.ops {
        f = edit::apply(f, op)?;
    }
    if let Some(spec) = &plan.resize {
        let (w, h) = parse_resize(spec, f.w, f.h)?;
        f = edit::apply(f, &Op::Resize { w, h })?;
    }
    let data = edit::encode(output, &f, plan.quality)?;
    rot_sys::fsutil::atomic_write(output, &data, 0o644)
        .with_context(|| format!("writing {}", output.display()))
}

fn batch_target(input: &Path, dir: Option<&Path>, pattern: &str, to: &str, n: usize) -> PathBuf {
    let stem = input
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let name = pattern
        .replace("{name}", &stem)
        .replace("{n}", &n.to_string());
    let folder = dir
        .map(Path::to_path_buf)
        .or_else(|| input.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    folder.join(format!("{name}.{to}"))
}

#[derive(Serialize)]
struct Converted {
    input: String,
    output: String,
}

fn batch(
    files: &[PathBuf],
    to: &str,
    dir: Option<&Path>,
    pattern: &str,
    force: bool,
    plan: &Plan,
) -> Result<Vec<Converted>> {
    if files.is_empty() {
        usage!("convert --to needs at least one input file");
    }
    if rot_codec::Format::from_extension(to).is_none() {
        usage!("--to takes a format Image can write, such as png, jpg or webp");
    }
    if pattern.contains(['/', '\\']) || pattern.is_empty() {
        usage!("--name is a file name pattern and cannot contain a folder");
    }
    let targets: Vec<PathBuf> = files
        .iter()
        .enumerate()
        .map(|(i, f)| batch_target(f, dir, pattern, to, i + 1))
        .collect();
    let mut seen = std::collections::HashSet::new();
    for (input, out) in files.iter().zip(&targets) {
        if !seen.insert(out.clone()) {
            usage!(
                "{} would be written more than once; use {{n}} in --name",
                out.display()
            );
        }
        if !force && (out == input || out.exists()) {
            usage!(
                "{} already exists; pass --force to overwrite it",
                out.display()
            );
        }
    }
    let mut done = Vec::new();
    let mut failed = 0usize;
    for (input, out) in files.iter().zip(&targets) {
        match convert_one(input, out, plan) {
            Ok(()) => done.push(Converted {
                input: input.display().to_string(),
                output: out.display().to_string(),
            }),
            Err(e) => {
                failed += 1;
                eprintln!("rot-image: {}: {e:#}", input.display());
            }
        }
    }
    if failed > 0 {
        anyhow::bail!("{failed} file(s) could not be converted");
    }
    Ok(done)
}

fn convert(args: Vec<String>) -> Result<()> {
    let mut files: Vec<PathBuf> = Vec::new();
    let (mut resize, mut rotate, mut flip, mut quality) = (None, None, None, 90u8);
    let (mut to, mut dir, mut pattern) = (None, None, "{name}".to_string());
    let (mut force, mut json) = (false, false);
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
            "--to" => to = Some(value("--to")?),
            "--out-dir" => dir = Some(PathBuf::from(value("--out-dir")?)),
            "--name" => pattern = value("--name")?,
            "--force" => force = true,
            "--json" => json = true,
            "--quality" => {
                quality = value("--quality")?
                    .parse()
                    .context("--quality takes a number from 1 to 100")?;
            }
            other if other.starts_with("--") => usage!("unknown option {other}"),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let plan = Plan::new(resize, rotate.as_deref(), flip.as_deref(), quality)?;
    let done = match to {
        Some(to) => batch(&files, &to, dir.as_deref(), &pattern, force, &plan)?,
        None => {
            let [input, output] = files.as_slice() else {
                usage!("convert takes an input and an output file, or inputs with --to FORMAT");
            };
            convert_one(input, output, &plan)?;
            vec![Converted {
                input: input.display().to_string(),
                output: output.display().to_string(),
            }]
        }
    };
    rot_core::cli::emit(json, &done, |done| {
        for c in done {
            println!("{}", c.output);
        }
    })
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
    if matches!(sub, "info" | "convert" | "thumbnail")
        && args.iter().any(|a| a == "-h" || a == "--help")
    {
        println!("{USAGE}");
        return Some(Ok(()));
    }
    match sub {
        "info" => Some(info(args)),
        "convert" => Some(convert(args)),
        "thumbnail" => Some(thumbnail(args)),
        _ => None,
    }
}
