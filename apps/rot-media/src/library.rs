use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::Accessor;
use rot_base::Lru;
use rot_ui::Image;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

pub const AUDIO: [&str; 14] = [
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "aac", "wav", "wma", "ape", "wv", "mka", "aiff",
    "aif",
];

const COVER_NAMES: [&str; 6] = ["cover", "folder", "front", "album", "albumart", "art"];
const COVER_EXTS: [&str; 3] = ["jpg", "jpeg", "png"];
const COVER_PX: u32 = 192;
const COVER_CACHE_BYTES: usize = 64 << 20;
const INDEX_MAX: u64 = 256 << 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Song {
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub track: u32,
    pub disc: u32,
    pub secs: u32,
    pub mtime: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Index {
    pub songs: Vec<Song>,
}

pub struct Covers {
    pub images: Lru<u64, Image>,
    pub paths: HashMap<u64, PathBuf>,
}

pub struct Scanned {
    pub index: Index,
    pub covers: Covers,
}

pub fn album_key(artist: &str, album: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (artist, album).hash(&mut h);
    h.finish()
}

fn cache_path() -> Option<PathBuf> {
    rot_sys::fsutil::xdg_state_home()
        .ok()
        .map(|s| s.join("rot/media/library.json"))
}

pub fn load_cached() -> Index {
    cache_path()
        .and_then(|p| rot_sys::fsutil::read_capped(&p, INDEX_MAX).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn store(index: &Index) {
    if let (Some(p), Ok(bytes)) = (cache_path(), serde_json::to_vec(index)) {
        let _ = rot_sys::fsutil::atomic_write(&p, &bytes, 0o644);
    }
}

fn mtime(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn read_song(path: &Path, mtime: u64) -> Option<Song> {
    let tagged = lofty::read_from_path(path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let text = |f: fn(&lofty::tag::Tag) -> Option<std::borrow::Cow<'_, str>>| {
        tag.and_then(f)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = text(|t| t.title());
    Some(Song {
        path: path.to_string_lossy().into_owned(),
        title: if title.is_empty() { stem } else { title },
        artist: text(|t| t.artist()),
        album: text(|t| t.album()),
        genre: text(|t| t.genre()),
        track: tag.and_then(|t| t.track()).unwrap_or(0),
        disc: tag.and_then(|t| t.disk()).unwrap_or(0),
        secs: u32::try_from(tagged.properties().duration().as_secs()).unwrap_or(0),
        mtime,
    })
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn scan(folders: &[PathBuf]) -> Scanned {
    let previous: HashMap<String, Song> = load_cached()
        .songs
        .into_iter()
        .map(|s| (s.path.clone(), s))
        .collect();
    let mut songs = Vec::new();
    for root in folders {
        for entry in WalkDir::new(root)
            .follow_links(true)
            .sort_by_file_name()
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file() && is_audio(e.path()))
        {
            let path = entry.path();
            let stamp = mtime(path);
            let key = path.to_string_lossy();
            match previous.get(key.as_ref()) {
                Some(s) if s.mtime == stamp => songs.push(s.clone()),
                _ => songs.extend(read_song(path, stamp)),
            }
        }
    }
    let index = Index { songs };
    store(&index);
    let covers = covers(&index);
    Scanned { index, covers }
}

fn cover_file(dir: &Path) -> Option<PathBuf> {
    let names = std::fs::read_dir(dir).ok()?;
    names.filter_map(Result::ok).map(|e| e.path()).find(|p| {
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let ext = p
            .extension()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        COVER_NAMES.contains(&stem.as_str()) && COVER_EXTS.contains(&ext.as_str())
    })
}

fn covers(index: &Index) -> Covers {
    let mut dirs: BTreeMap<u64, PathBuf> = BTreeMap::new();
    for s in &index.songs {
        if let Some(dir) = Path::new(&s.path).parent() {
            dirs.entry(album_key(&s.artist, &s.album))
                .or_insert_with(|| dir.to_path_buf());
        }
    }
    let mut out = Covers {
        images: Lru::new(COVER_CACHE_BYTES),
        paths: HashMap::new(),
    };
    for (key, dir) in dirs {
        let Some(file) = cover_file(&dir) else {
            continue;
        };
        let Ok(f) = rot_codec::thumbnail(&file, COVER_PX) else {
            continue;
        };
        let Ok(image) = Image::from_rgba(f.w, f.h, f.rgba) else {
            continue;
        };
        out.images
            .insert(key, image, f.w as usize * f.h as usize * 4);
        out.paths.insert(key, file);
    }
    out
}
