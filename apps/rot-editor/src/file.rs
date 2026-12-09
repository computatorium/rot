use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};

use crate::encoding::{self, Charset};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Eol {
    #[default]
    Lf,
    CrLf,
    Cr,
}

impl Eol {
    pub const ALL: [Eol; 3] = [Eol::Lf, Eol::CrLf, Eol::Cr];

    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::CrLf => "CRLF",
            Eol::Cr => "CR",
        }
    }

    pub fn parse(s: &str) -> Option<Eol> {
        Eol::ALL
            .into_iter()
            .find(|e| e.label().eq_ignore_ascii_case(s))
    }

    pub fn detect(text: &str) -> Eol {
        let head = text.get(..text.len().min(1 << 18)).unwrap_or(text);
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
        let mut prev = ' ';
        for c in head.chars() {
            match c {
                '\n' if prev == '\r' => {
                    crlf += 1;
                    cr = cr.saturating_sub(1);
                }
                '\n' => lf += 1,
                '\r' => cr += 1,
                _ => {}
            }
            prev = c;
        }
        if crlf > lf && crlf >= cr {
            Eol::CrLf
        } else if cr > lf && cr > crlf {
            Eol::Cr
        } else {
            Eol::Lf
        }
    }

    pub fn normalize(text: String) -> String {
        if text.contains('\r') {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text
        }
    }

    pub fn apply(self, text: &str) -> std::borrow::Cow<'_, str> {
        match self {
            Eol::Lf => text.into(),
            Eol::CrLf => text.replace('\n', "\r\n").into(),
            Eol::Cr => text.replace('\n', "\r").into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub mtime: Option<SystemTime>,
    pub len: u64,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(Stamp {
        mtime: m.modified().ok(),
        len: m.len(),
    })
}

pub struct Loaded {
    pub text: String,
    pub charset: Charset,
    pub eol: Eol,
    pub lossy: bool,
    pub binary: bool,
    pub stamp: Option<Stamp>,
    pub read_only: bool,
}

pub fn read(path: &Path, forced: Option<Charset>, max_mb: u64) -> Result<Loaded> {
    let meta = std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?;
    if !meta.is_file() {
        bail!("{} is not a regular file", path.display());
    }
    let max = max_mb << 20;
    if meta.len() > max {
        bail!(
            "{} is {} MB; the limit is {max_mb} MB (editor.max_file_mb)",
            path.display(),
            meta.len() >> 20
        );
    }
    let bytes = rot_sys::fsutil::read_bytes_capped(path, max)
        .with_context(|| format!("reading {}", path.display()))?;
    let d = encoding::decode(bytes, forced);
    let eol = Eol::detect(&d.text);
    Ok(Loaded {
        text: Eol::normalize(d.text),
        charset: d.charset,
        eol,
        lossy: d.lossy,
        binary: d.binary,
        stamp: Some(Stamp {
            mtime: meta.modified().ok(),
            len: meta.len(),
        }),
        read_only: meta.permissions().readonly(),
    })
}

pub fn write(path: &Path, bytes: &[u8]) -> Result<Option<Stamp>> {
    let direct = |why: anyhow::Error| -> Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)
            .map_err(|e| why.context(e))?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    };
    match rot_sys::fsutil::atomic_write(path, bytes, 0o644) {
        Ok(()) => {}
        Err(e) if path.exists() => {
            direct(e).with_context(|| format!("saving {}", path.display()))?;
        }
        Err(e) => return Err(e).with_context(|| format!("saving {}", path.display())),
    }
    Ok(stamp(path))
}
