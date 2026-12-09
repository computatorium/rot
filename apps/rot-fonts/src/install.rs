use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rot_core::fmt;
use rot_desktop::trash;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::meta;

const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

pub fn user_dir() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_data_home()?.join("fonts"))
}

pub fn is_user(path: &Path) -> bool {
    user_dir().is_ok_and(|d| path.starts_with(d))
}

pub fn validate(path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if FONT_EXTENSIONS.contains(&ext.as_str()) {
        return Ok(());
    }
    if ext == "woff" || ext == "woff2" {
        bail!(
            "{} is a web font; install a .ttf or .otf file instead",
            path.display()
        );
    }
    bail!("{} is not a .ttf, .otf, .ttc or .otc font", path.display())
}

fn clean(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().to_owned();
    if s.is_empty() { "Fonts".into() } else { s }
}

pub fn destination(src: &Path) -> Result<PathBuf> {
    validate(src)?;
    let data = meta::read_file(src).with_context(|| format!("cannot read {}", src.display()))?;
    let family = meta::family_name(&data, 0)
        .or_else(|| src.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
        .unwrap_or_default();
    let name = src
        .file_name()
        .with_context(|| format!("{} has no file name", src.display()))?;
    Ok(user_dir()?.join(clean(&family)).join(name))
}

pub fn copy(src: &Path, dest: &Path) -> Result<()> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let data = meta::read_file(src).with_context(|| format!("cannot read {}", src.display()))?;
    rot_sys::fsutil::atomic_write(dest, &data, 0o644)
}

pub fn refresh_cache() -> Result<(), String> {
    let run = || -> Result<(), String> {
        let dir = user_dir().map_err(|e| format!("{e:#}"))?;
        let out = Cmd::tool("fc-cache")
            .map_err(|e| format!("{e:#}"))?
            .arg("-f")
            .arg(dir)
            .capture(&CancelToken::new())
            .map_err(|e| format!("{e:#}"))?;
        if out.success() {
            Ok(())
        } else {
            Err(out
                .stderr_str()
                .lines()
                .next()
                .map_or_else(|| out.describe_failure("fc-cache"), str::to_owned))
        }
    };
    run()
}

pub fn owner(path: &Path) -> Option<String> {
    let out = Cmd::tool("pacman")
        .ok()?
        .arg("-Qo")
        .arg("-q")
        .arg(path)
        .capture(&CancelToken::new())
        .ok()?;
    if !out.success() {
        return None;
    }
    out.stdout_str().lines().next().map(|l| l.trim().to_owned())
}

pub fn remove(path: &Path) -> Result<()> {
    let home = trash::home_trash(&rot_sys::fsutil::xdg_data_home()?);
    let now = fmt::iso_local(fmt::now());
    trash::trash_path(path, &home, rot_sys::user::uid(), &now)
        .with_context(|| format!("cannot move {} to the Trash", path.display()))?;
    if let (Some(dir), Ok(root)) = (path.parent(), user_dir())
        && dir != root
        && dir.starts_with(&root)
    {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

fn reject_file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_config_home()?.join("fontconfig/conf.d/70-rot-fonts.conf"))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn write_rejects(paths: &[PathBuf]) -> Result<()> {
    let file = reject_file()?;
    if paths.is_empty() {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("cannot remove {}", file.display()))
            }
            _ => Ok(()),
        };
    }
    let mut out = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n  <selectfont>\n    <rejectfont>\n",
    );
    for p in paths {
        out.push_str(&format!(
            "      <glob>{}</glob>\n",
            escape(&p.to_string_lossy())
        ));
    }
    out.push_str("    </rejectfont>\n  </selectfont>\n</fontconfig>\n");
    rot_sys::fsutil::atomic_write(&file, out.as_bytes(), 0o644)
        .with_context(|| format!("writing {}", file.display()))
}
