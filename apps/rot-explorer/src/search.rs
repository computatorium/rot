use std::path::PathBuf;

use crate::mime::MimeDb;
use crate::model::Item;

const BATCH: usize = 64;
const CONTENT_MAX: u64 = 16 << 20;
const SNIFF: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub root: PathBuf,
    pub text: String,
    pub content: bool,
}

impl Query {
    pub fn label(&self) -> String {
        if self.content {
            format!("Files containing \"{}\"", self.text)
        } else {
            format!("Names matching \"{}\"", self.text)
        }
    }
}

fn content_matches(path: &std::path::Path, needle: &str) -> bool {
    let Ok(bytes) = rot_sys::fsutil::read_bytes_capped(path, CONTENT_MAX) else {
        return false;
    };
    let head = bytes.get(..SNIFF.min(bytes.len())).unwrap_or_default();
    if head.contains(&0) {
        return false;
    }
    String::from_utf8_lossy(&bytes)
        .to_lowercase()
        .contains(needle)
}

pub fn run(
    q: &Query,
    show_hidden: bool,
    db: &MimeDb,
    stop: &dyn Fn() -> bool,
    mut emit: impl FnMut(Vec<Item>),
) -> std::io::Result<()> {
    let needle = q.text.to_lowercase();
    let mut dirs = vec![q.root.clone()];
    let mut batch: Vec<Item> = Vec::new();
    let mut first = true;
    while let Some(dir) = dirs.pop() {
        if stop() {
            return Ok(());
        }
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if first => return Err(e),
            Err(_) => continue,
        };
        first = false;
        for e in rd.flatten() {
            if stop() {
                return Ok(());
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let path = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                dirs.push(path.clone());
            }
            let hit = if q.content {
                ft.is_file() && content_matches(&path, &needle)
            } else {
                name.to_lowercase().contains(&needle)
            };
            if hit && let Ok(it) = Item::stat(&path, db) {
                batch.push(it);
                if batch.len() >= BATCH {
                    emit(std::mem::take(&mut batch));
                }
            }
        }
    }
    if !batch.is_empty() {
        emit(batch);
    }
    Ok(())
}
