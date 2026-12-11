use std::path::{Path, PathBuf};

use rot_sys::fsutil;
use serde::{Deserialize, Serialize};

const PLAYLIST_CAP: u64 = 64 << 20;
const FRAMES: f64 = 75.0;

#[derive(Debug, thiserror::Error)]
pub enum PlaylistError {
    #[error("{0} is not a playlist Music can read")]
    Unsupported(String),
    #[error("{0}")]
    Io(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListEntry {
    pub target: String,
    pub title: String,
    pub artist: String,
    pub secs: Option<f64>,
    pub start: Option<f64>,
    pub end: Option<f64>,
}

pub fn is_playlist(path: &Path) -> bool {
    matches!(extension(path).as_str(), "m3u" | "m3u8" | "pls" | "cue")
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn playable_target(target: &str) -> bool {
    match target.split_once("://") {
        Some((scheme, _)) => matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https"),
        None => true,
    }
}

fn resolve(base: &Path, target: &str) -> String {
    if target.contains("://") || target.starts_with('/') {
        target.to_owned()
    } else {
        base.join(target).to_string_lossy().into_owned()
    }
}

pub fn read(path: &Path) -> Result<Vec<ListEntry>, PlaylistError> {
    let bytes = fsutil::read_bytes_capped(path, PLAYLIST_CAP)
        .map_err(|e| PlaylistError::Io(e.to_string()))?;
    let text = String::from_utf8(bytes)
        .unwrap_or_else(|e| e.into_bytes().iter().map(|b| char::from(*b)).collect());
    let base = path.parent().unwrap_or(Path::new("/"));
    let mut entries = match extension(path).as_str() {
        "m3u" | "m3u8" => parse_m3u(&text, base),
        "pls" => parse_pls(&text, base),
        "cue" => parse_cue(&text, base),
        other => return Err(PlaylistError::Unsupported(other.to_owned())),
    };
    entries.retain(|e| playable_target(&e.target));
    Ok(entries)
}

pub fn parse_m3u(text: &str, base: &Path) -> Vec<ListEntry> {
    let mut out = Vec::new();
    let mut pending: Option<(f64, String, String)> = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let (len, name) = info.split_once(',').unwrap_or((info, ""));
            let (artist, title) = name.split_once(" - ").unwrap_or(("", name));
            pending = Some((
                len.trim().parse().unwrap_or(-1.0),
                artist.trim().to_owned(),
                title.trim().to_owned(),
            ));
        } else if !line.starts_with('#') {
            let (secs, artist, title) =
                pending
                    .take()
                    .unwrap_or((-1.0, String::new(), String::new()));
            out.push(ListEntry {
                target: resolve(base, line),
                title,
                artist,
                secs: (secs >= 0.0).then_some(secs),
                ..ListEntry::default()
            });
        }
    }
    out
}

pub fn parse_pls(text: &str, base: &Path) -> Vec<ListEntry> {
    let mut entries: Vec<(usize, ListEntry)> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let split = key.find(|c: char| c.is_ascii_digit());
        let Some(at) = split else { continue };
        let (name, n) = key.split_at(at);
        let Ok(n) = n.parse::<usize>() else { continue };
        let slot = match entries.iter().position(|(i, _)| *i == n) {
            Some(p) => p,
            None => {
                entries.push((n, ListEntry::default()));
                entries.len() - 1
            }
        };
        let Some((_, e)) = entries.get_mut(slot) else {
            continue;
        };
        match name {
            "file" => e.target = resolve(base, value.trim()),
            "title" => e.title = value.trim().to_owned(),
            "length" => e.secs = value.trim().parse::<f64>().ok().filter(|l| *l >= 0.0),
            _ => {}
        }
    }
    entries.sort_by_key(|(i, _)| *i);
    entries
        .into_iter()
        .map(|(_, e)| e)
        .filter(|e| !e.target.is_empty())
        .collect()
}

fn cue_time(text: &str) -> Option<f64> {
    let mut p = text.split(':');
    let m: f64 = p.next()?.parse().ok()?;
    let s: f64 = p.next()?.parse().ok()?;
    let f: f64 = p.next()?.parse().ok()?;
    Some(m * 60.0 + s + f / FRAMES)
}

fn quoted(rest: &str) -> String {
    let r = rest.trim();
    match r.strip_prefix('"') {
        Some(inner) => inner.split('"').next().unwrap_or("").to_owned(),
        None => r.split_whitespace().next().unwrap_or("").to_owned(),
    }
}

pub fn parse_cue(text: &str, base: &Path) -> Vec<ListEntry> {
    let mut file = String::new();
    let mut album_artist = String::new();
    let mut out: Vec<ListEntry> = Vec::new();
    let mut in_track = false;
    for line in text.lines().map(str::trim) {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word.to_ascii_uppercase().as_str() {
            "FILE" => file = resolve(base, &quoted(rest)),
            "TRACK" => {
                in_track = true;
                out.push(ListEntry {
                    target: file.clone(),
                    artist: album_artist.clone(),
                    ..ListEntry::default()
                });
            }
            "TITLE" if in_track => {
                if let Some(e) = out.last_mut() {
                    e.title = quoted(rest);
                }
            }
            "PERFORMER" if in_track => {
                if let Some(e) = out.last_mut() {
                    e.artist = quoted(rest);
                }
            }
            "PERFORMER" => album_artist = quoted(rest),
            "INDEX" => {
                let mut p = rest.split_whitespace();
                if p.next() == Some("01")
                    && let Some(t) = p.next().and_then(cue_time)
                    && let Some(e) = out.last_mut()
                {
                    e.start = Some(t);
                }
            }
            _ => {}
        }
    }
    let starts: Vec<(String, Option<f64>)> =
        out.iter().map(|e| (e.target.clone(), e.start)).collect();
    for (i, e) in out.iter_mut().enumerate() {
        e.end = starts
            .get(i + 1)
            .filter(|(f, _)| *f == e.target)
            .and_then(|(_, s)| *s);
        if let (Some(s), Some(end)) = (e.start, e.end) {
            e.secs = Some((end - s).max(0.0));
        }
    }
    out
}

pub fn export_m3u8(entries: &[ListEntry]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for e in entries {
        let name = if e.artist.is_empty() {
            e.title.clone()
        } else {
            format!("{} - {}", e.artist, e.title)
        };
        let secs = e.secs.map_or(-1, |s| s as i64);
        out.push_str(&format!("#EXTINF:{secs},{name}\n{}\n", e.target));
    }
    out
}

fn dir() -> Option<PathBuf> {
    fsutil::xdg_data_home()
        .ok()
        .map(|d| d.join("rot/music/playlists"))
}

pub fn safe_name(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| if c == '/' || c.is_control() { '-' } else { c })
        .collect();
    n.trim().trim_start_matches('.').to_owned()
}

pub fn saved() -> Vec<String> {
    let Some(d) = dir() else { return Vec::new() };
    let mut names: Vec<String> = std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| extension(p) == "m3u8")
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

pub fn load_saved(name: &str) -> Vec<ListEntry> {
    dir()
        .and_then(|d| read(&d.join(format!("{}.m3u8", safe_name(name)))).ok())
        .unwrap_or_default()
}

pub fn save(name: &str, entries: &[ListEntry]) -> anyhow::Result<()> {
    let d = dir().ok_or_else(|| anyhow::anyhow!("no data directory"))?;
    fsutil::atomic_write(
        &d.join(format!("{}.m3u8", safe_name(name))),
        export_m3u8(entries).as_bytes(),
        0o644,
    )
}

pub fn delete(name: &str) -> std::io::Result<()> {
    match dir() {
        Some(d) => std::fs::remove_file(d.join(format!("{}.m3u8", safe_name(name)))),
        None => Ok(()),
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Smart {
    pub name: String,
    pub query: String,
    pub sort: String,
    pub descending: bool,
}

fn smart_path() -> Option<PathBuf> {
    dir().map(|d| d.join("smart.json"))
}

pub fn smart_list() -> Vec<Smart> {
    smart_path()
        .and_then(|p| fsutil::read_capped(&p, 1 << 20).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn smart_save(list: &[Smart]) -> anyhow::Result<()> {
    let p = smart_path().ok_or_else(|| anyhow::anyhow!("no data directory"))?;
    fsutil::atomic_write(&p, &serde_json::to_vec_pretty(list)?, 0o644)
}

pub fn rekey_saved(from: &str, to: &str) -> anyhow::Result<()> {
    for name in saved() {
        let mut entries = load_saved(&name);
        if entries.iter().any(|e| e.target == from) {
            for e in &mut entries {
                if e.target == from {
                    e.target = to.to_owned();
                }
            }
            save(&name, &entries)?;
        }
    }
    Ok(())
}
