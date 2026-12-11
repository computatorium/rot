use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rot_desktop::notify::Notification;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use serde::Serialize;

use crate::media::ImageFormat;

const CLIPBOARD_TIMEOUT: Duration = Duration::from_secs(10);
const TOAST_WAIT: Duration = Duration::from_secs(60);
const MAX_NAME_TRIES: u32 = 1000;
const FILE_MODE: u32 = 0o600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Brand {
    pub name: &'static str,
    pub software: &'static str,
    pub stem: &'static str,
}

pub const CAPTURE: Brand = Brand {
    name: "Capture",
    software: "Rot Capture",
    stem: "capture",
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Reveal,
    Edit,
    Copy,
    Delete,
}

impl Action {
    fn key(self) -> &'static str {
        match self {
            Action::Open => "open",
            Action::Reveal => "reveal",
            Action::Edit => "edit",
            Action::Copy => "copy",
            Action::Delete => "delete",
        }
    }

    fn from_key(key: &str) -> Option<Action> {
        [
            Action::Open,
            Action::Reveal,
            Action::Edit,
            Action::Copy,
            Action::Delete,
        ]
        .into_iter()
        .find(|a| a.key() == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Folder { dir: PathBuf, pattern: String },
    File(PathBuf),
    Stdout,
    Nowhere,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Out {
    pub brand: Brand,
    pub format: ImageFormat,
    pub quality: u8,
    pub target: Target,
    pub copy: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Delivered {
    pub path: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub format: &'static str,
    pub size_bytes: u64,
    pub copied: bool,
}

pub fn stamp(pattern: &str, brand: Brand) -> String {
    let now = jiff::Zoned::now();
    let name = rot_core::locale::strftime(&now, pattern);
    let clean: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { '-' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    if clean.is_empty() {
        brand.stem.to_string()
    } else {
        clean
    }
}

pub fn reserve(dir: &Path, stem: &str, ext: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    for n in 1..MAX_NAME_TRIES {
        let p = if n == 1 {
            dir.join(format!("{stem}.{ext}"))
        } else {
            dir.join(format!("{stem} {n}.{ext}"))
        };
        match rot_sys::fsutil::create_new(&p, FILE_MODE) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot create {}", p.display())),
        }
    }
    bail!("no free file name for {stem}.{ext} in {}", dir.display())
}

fn encode(px: &Pixels, format: ImageFormat, quality: u8, brand: Brand) -> Result<Vec<u8>> {
    let opts = rot_codec::EncodeOptions {
        quality,
        text: vec![("Software".into(), brand.software.into())],
    };
    rot_codec::encode(format.codec(), &px.rgba, px.width, px.height, &opts)
        .with_context(|| format!("encoding the {}", format.codec().extension()))
}

pub fn copy_png(bytes: Vec<u8>, mime: &str) -> Result<()> {
    let done = Cmd::tool("wl-copy")?
        .args(["--type", mime])
        .stdin_bytes(bytes)
        .timeout(CLIPBOARD_TIMEOUT)
        .capture(&CancelToken::new())?;
    if !done.success() {
        bail!("{}", done.describe_failure("wl-copy"));
    }
    Ok(())
}

pub fn deliver(px: &Pixels, out: &Out) -> Result<Delivered> {
    let codec = out.format.codec();
    let bytes = encode(px, out.format, out.quality, out.brand)?;
    let path = match &out.target {
        Target::Folder { dir, pattern } => {
            let p = reserve(dir, &stamp(pattern, out.brand), codec.extension())?;
            if let Err(e) = rot_sys::fsutil::atomic_write(&p, &bytes, FILE_MODE) {
                let _ = std::fs::remove_file(&p);
                return Err(e);
            }
            Some(p)
        }
        Target::File(p) => {
            rot_sys::fsutil::atomic_write(p, &bytes, FILE_MODE)?;
            Some(p.clone())
        }
        Target::Stdout => {
            let mut o = std::io::stdout().lock();
            o.write_all(&bytes).context("writing to standard output")?;
            o.flush().context("writing to standard output")?;
            None
        }
        Target::Nowhere => None,
    };
    if out.copy {
        let png = if codec == rot_codec::Format::Png {
            bytes.clone()
        } else {
            encode(px, ImageFormat::Png, out.quality, out.brand)?
        };
        copy_png(png, "image/png")?;
    }
    Ok(Delivered {
        path,
        width: px.width,
        height: px.height,
        format: codec.extension(),
        size_bytes: bytes.len() as u64,
        copied: out.copy,
    })
}

fn trash(path: &Path) -> Result<()> {
    let home = rot_desktop::trash::home_trash(&rot_sys::fsutil::xdg_data_home()?);
    let now = rot_core::fmt::iso_local(rot_core::fmt::now());
    rot_desktop::trash::trash_path(path, &home, rot_sys::user::uid(), &now)
        .with_context(|| format!("cannot move {} to the Trash", path.display()))?;
    Ok(())
}

pub fn act(action: Action, path: &Path) -> Result<()> {
    match action {
        Action::Open => rot_desktop::launch::open_path(path),
        Action::Reveal => rot_desktop::launch::launch(
            &["rot-explorer".to_string(), path.display().to_string()],
            None,
        ),
        Action::Edit => rot_desktop::launch::launch(
            &["rot-image".to_string(), path.display().to_string()],
            None,
        ),
        Action::Copy => {
            let bytes = rot_sys::fsutil::read_bytes_capped(path, rot_codec::FILE_MAX_BYTES)
                .with_context(|| format!("cannot read {}", path.display()))?;
            let mime = rot_codec::Format::from_extension(
                &path
                    .extension()
                    .map(|e| e.to_string_lossy())
                    .unwrap_or_default(),
            )
            .map_or("image/png", rot_codec::Format::mime);
            copy_png(bytes, mime)
        }
        Action::Delete => trash(path),
    }
}

pub struct Saved {
    pub brand: Brand,
    pub path: Option<PathBuf>,
    pub what: &'static str,
    pub detail: String,
    pub picture: bool,
    pub copied: bool,
}

impl Delivered {
    pub fn saved(&self, brand: Brand) -> Saved {
        Saved {
            brand,
            path: self.path.clone(),
            what: "Screenshot",
            detail: format!(
                "{} × {}, {}",
                self.width,
                self.height,
                rot_core::fmt::bytes(self.size_bytes)
            ),
            picture: true,
            copied: self.copied,
        }
    }
}

pub fn toast(s: &Saved) {
    let Some(path) = s.path.clone() else {
        if s.copied {
            let _ = rot_desktop::notify::send(s.brand.name, &format!("{} copied", s.what), "");
        }
        return;
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let body = format!("{name}\n{}", s.detail);
    let icon = if s.picture {
        path.display().to_string()
    } else {
        "video-x-generic".to_string()
    };
    let mut n = Notification::new(s.brand.name, &format!("{} saved", s.what))
        .body(&body)
        .icon(&icon)
        .action("default", "Open")
        .action(Action::Open.key(), "Open");
    if s.picture {
        n = n.action(Action::Edit.key(), "Edit in Image");
        if !s.copied {
            n = n.action(Action::Copy.key(), "Copy");
        }
    }
    n = n.action(Action::Delete.key(), "Delete");
    match rot_desktop::notify::show_and_wait(&n, TOAST_WAIT) {
        Ok((_, Some(key))) => {
            let action = if key == "default" {
                Some(Action::Open)
            } else {
                Action::from_key(&key)
            };
            if let Some(Err(e)) = action.map(|a| act(a, &path)) {
                rot_desktop::notify::problem(s.brand.name, "The action failed", &format!("{e:#}"));
            }
        }
        Ok((_, None)) => {}
        Err(e) => eprintln!("rot-{}: no notification: {e:#}", s.brand.stem),
    }
}
