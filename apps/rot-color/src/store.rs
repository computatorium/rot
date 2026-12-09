use std::path::PathBuf;

use anyhow::{Context, Result};
use rot_theme::Rgba;

use crate::palette::{self, Kind, Palette};

fn palettes_dir() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_data_home()?.join("rot/color/palettes"))
}

fn history_file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_state_home()?.join("rot/color/history.txt"))
}

pub fn stem(name: &str) -> String {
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
    if s.is_empty() { "palette".into() } else { s }
}

pub fn load_all() -> (Vec<Palette>, Vec<String>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let Ok(dir) = palettes_dir() else {
        return (found, problems);
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return (found, problems);
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| Kind::of(p) == Kind::Gpl)
        .collect();
    files.sort();
    for f in files {
        let text = match rot_sys::fsutil::read_capped(&f, 4 << 20) {
            Ok(t) => t,
            Err(e) => {
                problems.push(format!("{}: {e:#}", f.display()));
                continue;
            }
        };
        match palette::parse_gpl(&text) {
            Ok(mut p) => {
                if p.name.is_empty() {
                    p.name = f
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("palette")
                        .to_owned();
                }
                found.push(p);
            }
            Err(e) => problems.push(format!("{}: {e}", f.display())),
        }
    }
    (found, problems)
}

pub fn save(p: &Palette) -> Result<()> {
    let dir = palettes_dir()?;
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let file = dir.join(format!("{}.gpl", stem(&p.name)));
    rot_sys::fsutil::atomic_write(&file, palette::write_gpl(p).as_bytes(), 0o644)
}

pub fn delete(name: &str) -> Result<()> {
    let file = palettes_dir()?.join(format!("{}.gpl", stem(name)));
    match std::fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("cannot remove {}", file.display())),
    }
}

pub fn load_history(max: usize) -> Vec<Rgba> {
    let Ok(f) = history_file() else {
        return Vec::new();
    };
    rot_sys::fsutil::read_opt(&f)
        .ok()
        .flatten()
        .unwrap_or_default()
        .lines()
        .filter_map(|l| Rgba::parse(l.trim()).ok())
        .take(max)
        .collect()
}

pub fn save_history(colors: &[Rgba]) -> Result<()> {
    let f = history_file()?;
    if let Some(dir) = f.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text: String = colors.iter().map(|c| format!("{}\n", c.hex())).collect();
    rot_sys::fsutil::atomic_write(&f, text.as_bytes(), 0o644)
}
