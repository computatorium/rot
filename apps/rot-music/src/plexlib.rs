use std::collections::HashMap;

use rot_plex::stream::track_gain;
use rot_plex::{Library as PlexLibrary, MediaKind, Metadata, PlexError, Session, Sort, StreamKind};

use crate::library::scan::Progress;
use crate::library::{Format, Interner, Library, MULTI, Rec, Stamp, Tally};

pub fn name(machine: &str, library_key: &str) -> String {
    format!("plex-{machine}-{library_key}")
}

struct Album {
    genres: String,
    year: u32,
}

fn albums(session: &Session, lib: &PlexLibrary) -> Result<HashMap<String, Album>, PlexError> {
    let mut out = HashMap::new();
    let mut start = 0;
    loop {
        let page = session.items(lib, MediaKind::Album, Sort::Title, start)?;
        let done = page.complete() || page.items.is_empty();
        start += page.items.len() as u32;
        for a in page.items {
            let genres = a
                .genres
                .iter()
                .map(|g| g.tag.as_str())
                .collect::<Vec<_>>()
                .join(&MULTI.to_string());
            out.insert(
                a.rating_key.0,
                Album {
                    genres,
                    year: a.year.unwrap_or(0),
                },
            );
        }
        if done {
            return Ok(out);
        }
    }
}

fn rec_of(
    t: &Metadata,
    names: &mut Interner,
    album: Option<&Album>,
    album_gain: bool,
) -> Option<Rec> {
    let (media, part) = t.first_part()?;
    let stream = part
        .streams
        .iter()
        .find(|s| s.kind() == Some(StreamKind::Audio));
    let artist = if t.original_title.is_empty() {
        t.grandparent_title.as_str()
    } else {
        t.original_title.as_str()
    };
    let codec = if media.audio_codec.is_empty() {
        media.container.as_str()
    } else {
        media.audio_codec.as_str()
    };
    let thumb = if t.parent_thumb.is_empty() {
        t.art_path()
    } else {
        t.parent_thumb.as_str()
    };
    let gain = track_gain(t, album_gain).map_or(f32::NAN, |g| g as f32);
    Some(Rec {
        location: names.put(&part.key),
        remote: names.put(t.rating_key.as_str()),
        art_ref: names.put(thumb),
        title: names.put(&t.title),
        artist: names.put(artist),
        album_artist: names.put(&t.grandparent_title),
        album: names.put(&t.parent_title),
        genre: names.put(album.map_or("", |a| a.genres.as_str())),
        track: t.index.unwrap_or(0),
        disc: t.parent_index.unwrap_or(0),
        year: t.year.or(album.map(|a| a.year)).unwrap_or(0),
        duration_ms: u32::try_from(t.duration).unwrap_or(0),
        bitrate: media.bitrate.unwrap_or(0),
        sample_rate: stream.and_then(|s| s.sampling_rate).unwrap_or(0),
        bit_depth: stream.and_then(|s| s.bit_depth).unwrap_or(0),
        channels: media.audio_channels.unwrap_or(0),
        size: part.size,
        added: t.added_at,
        format: Format::from_name(codec).unwrap_or_default(),
        gain_track: gain,
        rating: Tally::new(t.user_rating.map_or(0, |r| (r + 0.5) as u32)),
        plays: Tally::new(t.view_count),
        last_played: Stamp::new(t.last_viewed_at),
        ..Rec::default()
    })
}

pub fn fetch(
    session: &Session,
    lib: &PlexLibrary,
    album_gain: bool,
    progress: &dyn Fn(Progress),
) -> Result<Library, PlexError> {
    let by_album = albums(session, lib)?;
    let mut names = Interner::new();
    let mut recs = Vec::new();
    let mut start = 0;
    loop {
        let page = session.items(lib, MediaKind::Track, Sort::Title, start)?;
        let done = page.complete() || page.items.is_empty();
        start += page.items.len() as u32;
        progress(Progress {
            done: start as usize,
            total: page.total as usize,
        });
        for t in &page.items {
            if let Some(r) = rec_of(
                t,
                &mut names,
                by_album.get(t.parent_rating_key.as_str()),
                album_gain,
            ) {
                recs.push(r);
            }
        }
        if done {
            break;
        }
    }
    Ok(Library {
        strings: names.finish(),
        recs,
    })
}
