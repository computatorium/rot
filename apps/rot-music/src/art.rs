use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use lofty::file::TaggedFileExt;
use rot_plex::Session;
use rot_sys::fsutil;

use crate::source::ArtRef;

pub const COVER_NAMES: [&str; 7] = [
    "cover", "folder", "front", "album", "albumart", "art", "artwork",
];
pub const COVER_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
const CACHE_LIMIT: u64 = 256 << 20;

pub fn key(parts: &[&str]) -> u64 {
    let mut h = DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

fn cache_dir() -> Option<PathBuf> {
    let d = fsutil::xdg_cache_home().ok()?.join("rot/music/art");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}

pub fn folder_cover(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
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

fn embedded(file: &Path, key: u64) -> Option<PathBuf> {
    let dest = cache_dir()?.join(format!("{key:016x}.img"));
    if dest.is_file() {
        return Some(dest);
    }
    let tagged = lofty::read_from_path(file).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let picture = tag.pictures().first()?;
    fsutil::atomic_write(&dest, picture.data(), 0o600).ok()?;
    Some(dest)
}

fn remote(session: &Session, path: &str, px: u32, key: u64) -> Option<PathBuf> {
    let dest = cache_dir()?.join(format!("{key:016x}-{px}.img"));
    if dest.is_file() {
        return Some(dest);
    }
    session.fetch_artwork(path, px, &dest).ok()?;
    Some(dest)
}

pub fn locate(art: &ArtRef, key: u64, px: u32, session: Option<&Session>) -> Option<PathBuf> {
    match art {
        ArtRef::Folder(dir) => folder_cover(dir),
        ArtRef::Embedded(file) => embedded(file, key),
        ArtRef::Remote { path } => remote(session?, path, px, key),
    }
}

pub type Sessions = std::sync::Arc<std::sync::Mutex<Vec<Session>>>;

pub fn thumb_path(art: &ArtRef, machine: &str) -> PathBuf {
    match art {
        ArtRef::Folder(dir) => dir.clone(),
        ArtRef::Embedded(file) => file.clone(),
        ArtRef::Remote { path } => PathBuf::from(format!("{machine}{path}")),
    }
}

pub fn thumb(sessions: &Sessions, edge: u32, path: &Path) -> Option<rot_ui::Image> {
    let text = path.to_string_lossy();
    let key = key(&[text.as_ref()]);
    let file = if path.is_absolute() {
        let art = if path.is_dir() {
            ArtRef::Folder(path.to_path_buf())
        } else {
            ArtRef::Embedded(path.to_path_buf())
        };
        locate(&art, key, edge, None)?
    } else {
        let (machine, art) = text.split_once('/')?;
        let session = sessions
            .lock()
            .ok()?
            .iter()
            .find(|s| s.machine_id() == machine)
            .cloned()?;
        locate(
            &ArtRef::Remote {
                path: format!("/{art}"),
            },
            key,
            edge,
            Some(&session),
        )?
    };
    let frame = rot_codec::thumbnail(&file, edge).ok()?;
    rot_ui::Image::from_rgba(frame.w, frame.h, frame.rgba).ok()
}

pub fn prune() {
    let Some(dir) = cache_dir() else { return };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.len(), m.modified().ok()?))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.2);
    for (path, size, _) in files {
        if total <= CACHE_LIMIT {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}
