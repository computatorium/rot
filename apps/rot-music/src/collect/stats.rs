use std::collections::{BTreeMap, HashSet};

use rot_core::fmt::{bytes, count, duration};

use crate::library::{Art, Library, TrackId};

pub fn report(lib: &Library, ids: &[u32]) -> Vec<String> {
    let mut artists: HashSet<String> = HashSet::new();
    let mut albums: HashSet<(String, String)> = HashSet::new();
    let mut genres: HashSet<String> = HashSet::new();
    let mut formats: BTreeMap<&'static str, u32> = BTreeMap::new();
    let mut decades: BTreeMap<u32, u32> = BTreeMap::new();
    let (mut secs, mut size, mut kbps, mut rated, mut plays) = (0u64, 0u64, 0u64, 0u32, 0u64);
    let (mut lossless, mut no_art, mut with_bitrate) = (0u32, 0u32, 0u32);
    for id in ids {
        let Some(t) = lib.track(TrackId(*id)) else {
            continue;
        };
        artists.insert(t.album_artist().to_lowercase());
        albums.insert((t.album_artist().to_lowercase(), t.album().to_lowercase()));
        for g in crate::library::values(t.genre()) {
            genres.insert(g.to_lowercase());
        }
        let r = t.rec;
        secs += u64::from(r.duration_ms) / 1000;
        size += r.size;
        plays += u64::from(r.plays.get());
        if r.bitrate > 0 {
            kbps += u64::from(r.bitrate);
            with_bitrate += 1;
        }
        if r.rating.get() > 0 {
            rated += 1;
        }
        if r.format.lossless() {
            lossless += 1;
        }
        if r.art == Art::None {
            no_art += 1;
        }
        *formats.entry(r.format.name()).or_insert(0) += 1;
        if r.year > 0 {
            *decades.entry(r.year / 10 * 10).or_insert(0) += 1;
        }
    }
    let tracks = ids.len();
    let mut lines = vec![
        count(tracks, "track", "tracks"),
        count(artists.len(), "artist", "artists"),
        count(albums.len(), "album", "albums"),
        count(genres.len(), "genre", "genres"),
        format!("Playing time {}", duration(secs)),
        format!("Size {}", bytes(size)),
        format!(
            "Average bitrate {} kbps",
            kbps.checked_div(u64::from(with_bitrate)).unwrap_or(0)
        ),
        format!("{lossless} of {tracks} tracks are lossless"),
        format!("{no_art} tracks have no artwork"),
        format!("{rated} tracks are rated, {plays} plays in total"),
        String::new(),
        "Formats".to_owned(),
    ];
    let mut by_count: Vec<(&&str, &u32)> = formats.iter().collect();
    by_count.sort_by(|a, b| b.1.cmp(a.1));
    lines.extend(by_count.iter().map(|(f, n)| format!("  {f}: {n}")));
    lines.push(String::new());
    lines.push("Decades".to_owned());
    lines.extend(decades.iter().map(|(d, n)| format!("  {d}s: {n}")));
    lines
}
