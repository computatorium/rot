use std::path::PathBuf;

use anyhow::Result;
use rot_sys::fsutil::{atomic_write, read_capped, xdg_state_home};

const MAX: u64 = 4 << 20;

fn path(name: &str) -> Result<PathBuf> {
    Ok(xdg_state_home()?.join("rot/calculate").join(name))
}

pub fn load_sheet() -> String {
    path("sheet.txt")
        .and_then(|p| read_capped(&p, MAX))
        .unwrap_or_default()
}

pub fn save_sheet(text: &str) -> Result<()> {
    atomic_write(&path("sheet.txt")?, text.as_bytes(), 0o600)
}

pub fn load_history() -> Vec<(String, String)> {
    let text = path("history.txt")
        .and_then(|p| read_capped(&p, MAX))
        .unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

pub fn export_history(to: &std::path::Path, items: &[(String, String)]) -> Result<()> {
    let mut text = String::new();
    for (e, r) in items {
        text.push_str(e);
        text.push_str(" = ");
        text.push_str(r);
        text.push('\n');
    }
    atomic_write(to, text.as_bytes(), 0o644)
}

pub fn save_history(items: &[(String, String)]) -> Result<()> {
    let mut text = String::new();
    for (e, r) in items {
        text.push_str(&e.replace(['\t', '\n'], " "));
        text.push('\t');
        text.push_str(&r.replace(['\t', '\n'], " "));
        text.push('\n');
    }
    atomic_write(&path("history.txt")?, text.as_bytes(), 0o600)
}
