use std::ffi::CStr;
use std::path::Path;

use anyhow::{Result, bail};

use crate::common::cancel::CancelToken;
use crate::common::process::Cmd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSize {
    Small,
    Medium,
    Large,
    Huge,
}

impl TextSize {
    pub const ALL: [TextSize; 4] = [
        TextSize::Small,
        TextSize::Medium,
        TextSize::Large,
        TextSize::Huge,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TextSize::Small => "Small (8x16)",
            TextSize::Medium => "Medium (12x24)",
            TextSize::Large => "Large (14x28)",
            TextSize::Huge => "Huge (16x32)",
        }
    }

    /// Terminus console font names (terminus_font: share/consolefonts).
    pub fn font(self) -> &'static str {
        match self {
            TextSize::Small => "ter-v16n",
            TextSize::Medium => "ter-v24n",
            TextSize::Large => "ter-v28n",
            TextSize::Huge => "ter-v32n",
        }
    }
}

pub fn tty_name() -> Option<String> {
    // SAFETY: ttyname's static buffer is copied before any other call could overwrite it.
    unsafe {
        let p = libc::ttyname(0);
        if p.is_null() {
            None
        } else {
            Some(CStr::from_ptr(p).to_string_lossy().into_owned())
        }
    }
}

/// The local Linux console: TERM=linux on /dev/ttyN.
pub fn linux_vt() -> Option<String> {
    if std::env::var("TERM").ok().as_deref() != Some("linux") {
        return None;
    }
    let tty = tty_name()?;
    let n = tty.strip_prefix("/dev/tty")?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then_some(tty)
}

fn font_dirs() -> Vec<std::path::PathBuf> {
    let mut v = vec![std::path::PathBuf::from("/etc/kbd/consolefonts")];
    if let Some(p) = crate::common::tools::find("setfont")
        && let Some(prefix) = p.parent().and_then(Path::parent)
    {
        v.push(prefix.join("share/consolefonts"));
    }
    v
}

pub fn font_available(size: TextSize) -> bool {
    font_dirs().iter().any(|d| {
        ["psf.gz", "psfu.gz", "psf"]
            .iter()
            .any(|ext| d.join(format!("{}.{ext}", size.font())).exists())
    })
}

pub fn set_size(tty: &str, size: TextSize) -> Result<()> {
    if !font_available(size) {
        bail!(
            "The console font {} is not installed on this installer image.",
            size.font()
        );
    }
    let out = Cmd::tool("setfont")?
        .args(["-C", tty, size.font()])
        .capture(&CancelToken::new())?;
    if !out.success() {
        bail!(out.describe_failure("setfont"));
    }
    Ok(())
}
