use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::meta::{self, Traits};

const MAX_CACHE_BYTES: u64 = 16 << 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Item {
    mtime: u64,
    len: u64,
    traits: Traits,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    faces: HashMap<String, Item>,
}

fn file() -> Result<PathBuf> {
    Ok(rot_sys::fsutil::xdg_cache_home()?.join("rot/fonts/traits.json"))
}

fn load() -> Store {
    file()
        .ok()
        .and_then(|f| rot_sys::fsutil::read_bytes_capped(&f, MAX_CACHE_BYTES).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((mtime, m.len()))
}

pub fn scan(work: Vec<(String, PathBuf, u32)>) -> (Vec<(String, Traits)>, Option<String>) {
    let mut store = load();
    let mut live: HashMap<String, Item> = HashMap::new();
    let mut out = Vec::new();
    for (name, path, index) in work {
        let key = format!("{}#{index}", path.display());
        let Some((mtime, len)) = stamp(&path) else {
            continue;
        };
        let item = match store.faces.remove(&key) {
            Some(i) if i.mtime == mtime && i.len == len => Some(i),
            _ => meta::traits(&path, index).map(|traits| Item { mtime, len, traits }),
        };
        if let Some(i) = item {
            out.push((name, i.traits.clone()));
            live.insert(key, i);
        }
    }
    let saved = file().and_then(|f| {
        let bytes = serde_json::to_vec(&Store { faces: live })?;
        rot_sys::fsutil::atomic_write(&f, &bytes, 0o644)
    });
    rot_sys::mem::release_heap();
    (out, saved.err().map(|e| format!("{e:#}")))
}
