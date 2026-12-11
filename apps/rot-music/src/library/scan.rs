use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};
use walkdir::WalkDir;

use super::rec::{AUDIO_EXTENSIONS, Art, Format, NO_VALUE, Rec};
use super::strings::{Interner, Strings};
use super::{Library, MULTI};

const COVER_NAMES: [&str; 7] = [
    "cover", "folder", "front", "album", "albumart", "art", "artwork",
];
const COVER_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
const WATCH_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

pub struct Scanned {
    pub library: Library,
    pub dirs: Vec<PathBuf>,
    pub changed: usize,
    pub removed: usize,
    pub offline: Vec<PathBuf>,
    pub truncated: bool,
}

struct Found {
    path: PathBuf,
    mtime: u64,
    size: u64,
}

fn audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn walk(folders: &[PathBuf]) -> (Vec<Found>, Vec<PathBuf>, bool) {
    let mut truncated = false;
    let mut found = Vec::new();
    let mut dirs = BTreeSet::new();
    for root in folders {
        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.file_type().is_dir() {
                if dirs.len() < WATCH_LIMIT {
                    dirs.insert(entry.path().to_path_buf());
                } else {
                    truncated = true;
                }
                continue;
            }
            if !entry.file_type().is_file() || !audio(entry.path()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            found.push(Found {
                path: entry.into_path(),
                mtime,
                size: meta.len(),
            });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found.dedup_by(|a, b| a.path == b.path);
    (found, dirs.into_iter().collect(), truncated)
}

fn joined<'a>(values: impl Iterator<Item = &'a str>) -> String {
    values
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(&MULTI.to_string())
}

fn multi(tag: Option<&Tag>, keys: &[ItemKey]) -> String {
    let Some(tag) = tag else {
        return String::new();
    };
    keys.iter()
        .map(|k| joined(tag.get_strings(k)))
        .find(|j| !j.is_empty())
        .unwrap_or_default()
}

fn one(tag: Option<&Tag>, key: ItemKey) -> String {
    tag.and_then(|t| t.get_string(&key))
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

fn gain(tag: Option<&Tag>, key: ItemKey) -> f32 {
    one(tag, key)
        .trim_end_matches(|c: char| c.is_alphabetic() || c.is_whitespace())
        .parse::<f32>()
        .unwrap_or(NO_VALUE)
}

fn year(tag: Option<&Tag>) -> u32 {
    tag.and_then(Accessor::year).unwrap_or_else(|| {
        one(tag, ItemKey::RecordingDate)
            .chars()
            .take(4)
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    })
}

fn format_of(kind: FileType, ext: &str, bit_depth: Option<u8>) -> Format {
    match kind {
        FileType::Flac => Format::Flac,
        FileType::Mpeg => Format::Mp3,
        FileType::Aac => Format::Aac,
        FileType::Mp4 if bit_depth.is_some() => Format::Alac,
        FileType::Mp4 => Format::Aac,
        FileType::Opus => Format::Opus,
        FileType::Vorbis => Format::Vorbis,
        FileType::Wav => Format::Wav,
        FileType::Aiff => Format::Aiff,
        FileType::WavPack => Format::WavPack,
        FileType::Ape => Format::Ape,
        _ => Format::from_extension(ext).unwrap_or_default(),
    }
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read_file(f: &Found) -> Option<(Rec, Strings)> {
    let ext = f.path.extension()?.to_str()?.to_ascii_lowercase();
    let mut names = Interner::new();
    let mut rec = Rec {
        mtime: f.mtime,
        size: f.size,
        ..Rec::default()
    };
    rec.location = names.put(&f.path.to_string_lossy());
    let parsed = Probe::open(&f.path)
        .ok()
        .and_then(|p| p.options(ParseOptions::new()).read().ok());
    let Some(tagged) = parsed else {
        rec.format = Format::from_extension(&ext)?;
        rec.title = names.put(&stem(&f.path));
        return Some((rec, names.finish()));
    };
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let props = tagged.properties();
    let title = one(tag, ItemKey::TrackTitle);
    let fallback = stem(&f.path);
    rec.title = names.put(if title.is_empty() { &fallback } else { &title });
    rec.artist = names.put(&multi(tag, &[ItemKey::TrackArtists, ItemKey::TrackArtist]));
    rec.album_artist = names.put(&multi(tag, &[ItemKey::AlbumArtist]));
    rec.album = names.put(&one(tag, ItemKey::AlbumTitle));
    rec.genre = names.put(&multi(tag, &[ItemKey::Genre]));
    rec.composer = names.put(&multi(tag, &[ItemKey::Composer]));
    rec.comment = names.put(&one(tag, ItemKey::Comment));
    rec.title_sort = names.put(&one(tag, ItemKey::TrackTitleSortOrder));
    rec.artist_sort = names.put(&one(tag, ItemKey::TrackArtistSortOrder));
    rec.album_artist_sort = names.put(&one(tag, ItemKey::AlbumArtistSortOrder));
    rec.album_sort = names.put(&one(tag, ItemKey::AlbumTitleSortOrder));
    rec.mb_track = names.put(&one(tag, ItemKey::MusicBrainzRecordingId));
    rec.mb_album = names.put(&one(tag, ItemKey::MusicBrainzReleaseId));
    rec.mb_artist = names.put(&one(tag, ItemKey::MusicBrainzArtistId));
    rec.mb_group = names.put(&one(tag, ItemKey::MusicBrainzReleaseGroupId));
    rec.track = tag.and_then(Accessor::track).unwrap_or(0);
    rec.track_total = tag.and_then(Accessor::track_total).unwrap_or(0);
    rec.disc = tag.and_then(Accessor::disk).unwrap_or(0);
    rec.disc_total = tag.and_then(Accessor::disk_total).unwrap_or(0);
    rec.year = year(tag);
    rec.duration_ms = u32::try_from(props.duration().as_millis()).unwrap_or(u32::MAX);
    rec.bitrate = props
        .audio_bitrate()
        .or(props.overall_bitrate())
        .unwrap_or(0);
    rec.sample_rate = props.sample_rate().unwrap_or(0);
    rec.bit_depth = props.bit_depth().map_or(0, u32::from);
    rec.channels = props.channels().map_or(0, u32::from);
    rec.format = format_of(tagged.file_type(), &ext, props.bit_depth());
    rec.gain_track = gain(tag, ItemKey::ReplayGainTrackGain);
    rec.gain_album = gain(tag, ItemKey::ReplayGainAlbumGain);
    rec.peak_track = gain(tag, ItemKey::ReplayGainTrackPeak);
    rec.peak_album = gain(tag, ItemKey::ReplayGainAlbumPeak);
    if tag.is_some_and(|t| !t.pictures().is_empty()) {
        rec.art = Art::Embedded;
    }
    Some((rec, names.finish()))
}

pub fn folder_art(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .any(|e| {
            let p = e.path();
            let name = p
                .file_stem()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let ext = p
                .extension()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            COVER_NAMES.contains(&name.as_str()) && COVER_EXTS.contains(&ext.as_str())
        })
}

pub fn absorb(into: &mut Interner, mut rec: Rec, from: &Strings) -> Rec {
    for id in rec.strings_mut() {
        *id = into.put(from.get(*id));
    }
    rec
}

type Parsed = (usize, Option<(Rec, Strings)>);

fn parse_all(work: &[&Found], progress: &(dyn Fn(Progress) + Sync)) -> Vec<Option<(Rec, Strings)>> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let out: Mutex<Vec<Parsed>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut mine = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(f) = work.get(i) else { break };
                    mine.push((i, read_file(f)));
                    let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if d.is_multiple_of(64) {
                        progress(Progress {
                            done: d,
                            total: work.len(),
                        });
                    }
                }
                if let Ok(mut g) = out.lock() {
                    g.extend(mine);
                }
            });
        }
    });
    let mut results = out.into_inner().unwrap_or_default();
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

pub fn scan(
    folders: &[PathBuf],
    previous: &Library,
    now: i64,
    progress: &(dyn Fn(Progress) + Sync),
) -> Scanned {
    let offline: Vec<PathBuf> = folders.iter().filter(|f| !f.is_dir()).cloned().collect();
    let online: Vec<PathBuf> = folders.iter().filter(|f| f.is_dir()).cloned().collect();
    let (found, dirs, truncated) = walk(&online);
    let old: HashMap<&str, &Rec> = previous
        .recs
        .iter()
        .map(|r| (previous.strings.get(r.location), r))
        .collect();
    let mut reused: Vec<Option<&Rec>> = Vec::with_capacity(found.len());
    let mut work: Vec<&Found> = Vec::new();
    for f in &found {
        let hit = old
            .get(f.path.to_string_lossy().as_ref())
            .copied()
            .filter(|r| r.mtime == f.mtime && r.size == f.size);
        if hit.is_none() {
            work.push(f);
        }
        reused.push(hit);
    }
    let changed = work.len();
    let mut parsed = parse_all(&work, progress).into_iter();
    let mut names = Interner::new();
    let mut recs = Vec::with_capacity(found.len());
    let mut art_dirs: HashMap<PathBuf, bool> = HashMap::new();
    for (f, hit) in found.iter().zip(reused) {
        let mut rec = match hit {
            Some(r) => absorb(&mut names, r.clone(), &previous.strings),
            None => match parsed.next().flatten() {
                Some((r, s)) => {
                    let prior = old.get(f.path.to_string_lossy().as_ref());
                    let mut r = absorb(&mut names, r, &s);
                    r.added = prior.map_or(now, |p| p.added);
                    r
                }
                None => continue,
            },
        };
        if rec.art != Art::Embedded
            && let Some(dir) = f.path.parent()
        {
            let has = *art_dirs
                .entry(dir.to_path_buf())
                .or_insert_with(|| folder_art(dir));
            rec.art = if has { Art::Folder } else { Art::None };
        }
        recs.push(rec);
    }
    let mut kept = 0;
    for r in &previous.recs {
        let p = Path::new(previous.strings.get(r.location));
        if offline.iter().any(|o| p.starts_with(o)) {
            recs.push(absorb(&mut names, r.clone(), &previous.strings));
            kept += 1;
        }
    }
    let removed = old
        .keys()
        .filter(|p| {
            found
                .binary_search_by(|f| f.path.as_os_str().cmp(std::ffi::OsStr::new(p)))
                .is_err()
        })
        .count()
        .saturating_sub(kept);
    Scanned {
        library: Library {
            strings: names.finish(),
            recs,
        },
        dirs,
        changed,
        removed,
        offline,
        truncated,
    }
}
