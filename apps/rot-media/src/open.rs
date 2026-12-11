use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

pub const AUDIO: [&str; 14] = [
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "aac", "wav", "wma", "ape", "wv", "mka", "aiff",
    "aif",
];

const VIDEO: [&str; 16] = [
    "mkv", "mp4", "webm", "avi", "mov", "wmv", "flv", "m4v", "mpg", "mpeg", "ts", "m2ts", "ogv",
    "3gp", "vob", "mts",
];
const LISTS: [&str; 3] = ["m3u", "m3u8", "pls"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub target: String,
    pub list: bool,
}

fn ext(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_media(path: &Path) -> bool {
    let e = ext(path);
    AUDIO.contains(&e.as_str()) || VIDEO.contains(&e.as_str()) || LISTS.contains(&e.as_str())
}

pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let num = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    let s = s.trim_start_matches('0').to_string();
                    (s.len(), s)
                };
                let o = num(&mut x).cmp(&num(&mut y));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(p), Some(q)) => {
                let o = p.to_lowercase().cmp(q.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = WalkDir::new(dir)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(walkdir::DirEntry::into_path)
        .collect();
    files.sort_by(|a, b| natural(&a.to_string_lossy(), &b.to_string_lossy()));
    files
}

pub fn expand(inputs: &[String]) -> Vec<Item> {
    let mut out = Vec::new();
    for input in inputs {
        let path = Path::new(input);
        if path.is_dir() {
            out.extend(walk(path).into_iter().map(|p| item(&p)));
        } else if path.exists() {
            out.push(item(path));
        } else if let Some(p) = rot_core::uri::file_uri_path(input) {
            out.push(item(&p));
        } else if rot_core::uri::scheme(input).is_some() {
            out.push(Item {
                target: input.clone(),
                list: false,
            });
        }
    }
    out
}

fn item(p: &Path) -> Item {
    Item {
        target: p.to_string_lossy().into_owned(),
        list: LISTS.contains(&ext(p).as_str()),
    }
}

pub fn m3u(paths: &[String]) -> String {
    let mut s = String::from("#EXTM3U\n");
    for p in paths {
        s.push_str(p);
        s.push('\n');
    }
    s
}

pub fn media_patterns() -> Vec<String> {
    AUDIO
        .iter()
        .chain(VIDEO.iter())
        .chain(LISTS.iter())
        .map(|e| format!("*.{e}"))
        .collect()
}
