use std::path::{Path, PathBuf};

use rot_playback::{AUDIO_EXTENSIONS, PLAYLIST_EXTENSIONS, VIDEO_EXTENSIONS};
use walkdir::WalkDir;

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
    [
        &AUDIO_EXTENSIONS[..],
        &VIDEO_EXTENSIONS,
        &PLAYLIST_EXTENSIONS,
    ]
    .iter()
    .any(|list| list.contains(&e.as_str()))
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = WalkDir::new(dir)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(walkdir::DirEntry::into_path)
        .collect();
    files.sort_by(|a, b| rot_base::natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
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
        list: PLAYLIST_EXTENSIONS.contains(&ext(p).as_str()),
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
    AUDIO_EXTENSIONS
        .iter()
        .chain(VIDEO_EXTENSIONS.iter())
        .chain(PLAYLIST_EXTENSIONS.iter())
        .map(|e| format!("*.{e}"))
        .collect()
}
