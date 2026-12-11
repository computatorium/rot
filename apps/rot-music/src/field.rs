use std::borrow::Cow;

use rot_core::fmt::{bytes, clock, date as format_date};
use rot_core::locale::{self, CivilDate};

use crate::library::{Track, display};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    Artist,
    AlbumArtist,
    Album,
    Genre,
    Composer,
    Year,
    Track,
    Disc,
    Length,
    Bitrate,
    SampleRate,
    BitDepth,
    Channels,
    Format,
    Size,
    Rating,
    Plays,
    LastPlayed,
    Added,
    Modified,
    Gain,
    Comment,
    Path,
    Folder,
    Art,
    MusicBrainz,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Count,
    Duration,
    Bytes,
    Stars,
    Date,
    Decibels,
    Hertz,
}

impl Kind {
    pub fn numeric(self) -> bool {
        self != Kind::Text
    }
}

pub struct Info {
    pub field: Field,
    pub key: &'static str,
    pub aliases: &'static [&'static str],
    pub title: &'static str,
    pub chars: f32,
    pub kind: Kind,
    pub default_on: bool,
}

const fn info(
    field: Field,
    key: &'static str,
    aliases: &'static [&'static str],
    title: &'static str,
    chars: f32,
    kind: Kind,
    default_on: bool,
) -> Info {
    Info {
        field,
        key,
        aliases,
        title,
        chars,
        kind,
        default_on,
    }
}

pub const FIELDS: [Info; 27] = [
    info(
        Field::Title,
        "title",
        &["name", "track_title"],
        "Title",
        32.0,
        Kind::Text,
        true,
    ),
    info(
        Field::Artist,
        "artist",
        &[],
        "Artist",
        24.0,
        Kind::Text,
        true,
    ),
    info(
        Field::AlbumArtist,
        "albumartist",
        &["album_artist", "aa"],
        "Album artist",
        24.0,
        Kind::Text,
        false,
    ),
    info(Field::Album, "album", &[], "Album", 28.0, Kind::Text, true),
    info(Field::Genre, "genre", &[], "Genre", 14.0, Kind::Text, true),
    info(
        Field::Composer,
        "composer",
        &[],
        "Composer",
        20.0,
        Kind::Text,
        false,
    ),
    info(
        Field::Year,
        "year",
        &["date"],
        "Year",
        6.0,
        Kind::Count,
        true,
    ),
    info(
        Field::Track,
        "track",
        &["tracknumber", "no"],
        "No.",
        5.0,
        Kind::Count,
        true,
    ),
    info(
        Field::Disc,
        "disc",
        &["discnumber"],
        "Disc",
        5.0,
        Kind::Count,
        false,
    ),
    info(
        Field::Length,
        "length",
        &["duration", "time"],
        "Length",
        8.0,
        Kind::Duration,
        true,
    ),
    info(
        Field::Bitrate,
        "bitrate",
        &["kbps"],
        "Bitrate",
        8.0,
        Kind::Count,
        false,
    ),
    info(
        Field::SampleRate,
        "samplerate",
        &["rate"],
        "Sample rate",
        10.0,
        Kind::Hertz,
        false,
    ),
    info(
        Field::BitDepth,
        "bitdepth",
        &["bits"],
        "Bits",
        6.0,
        Kind::Count,
        false,
    ),
    info(
        Field::Channels,
        "channels",
        &[],
        "Ch.",
        5.0,
        Kind::Count,
        false,
    ),
    info(
        Field::Format,
        "format",
        &["codec", "type"],
        "Format",
        8.0,
        Kind::Text,
        true,
    ),
    info(Field::Size, "size", &[], "Size", 9.0, Kind::Bytes, false),
    info(
        Field::Rating,
        "rating",
        &["stars"],
        "Rating",
        8.0,
        Kind::Stars,
        true,
    ),
    info(
        Field::Plays,
        "plays",
        &["playcount"],
        "Plays",
        6.0,
        Kind::Count,
        false,
    ),
    info(
        Field::LastPlayed,
        "lastplayed",
        &["played"],
        "Last played",
        12.0,
        Kind::Date,
        false,
    ),
    info(Field::Added, "added", &[], "Added", 12.0, Kind::Date, false),
    info(
        Field::Modified,
        "modified",
        &["mtime"],
        "Modified",
        12.0,
        Kind::Date,
        false,
    ),
    info(
        Field::Gain,
        "gain",
        &["replaygain", "rg"],
        "Gain",
        9.0,
        Kind::Decibels,
        false,
    ),
    info(
        Field::Comment,
        "comment",
        &[],
        "Comment",
        24.0,
        Kind::Text,
        false,
    ),
    info(
        Field::Path,
        "path",
        &["file", "location"],
        "Path",
        40.0,
        Kind::Text,
        false,
    ),
    info(
        Field::Folder,
        "folder",
        &["dir"],
        "Folder",
        30.0,
        Kind::Text,
        false,
    ),
    info(Field::Art, "art", &["cover"], "Art", 7.0, Kind::Text, false),
    info(
        Field::MusicBrainz,
        "mbid",
        &["musicbrainz"],
        "MusicBrainz",
        36.0,
        Kind::Text,
        false,
    ),
];

impl Field {
    pub fn index(self) -> usize {
        FIELDS.iter().position(|i| i.field == self).unwrap_or(0)
    }

    pub fn info(self) -> &'static Info {
        FIELDS.get(self.index()).unwrap_or(&FIELDS[0])
    }

    pub fn at(index: usize) -> Option<Field> {
        FIELDS.get(index).map(|i| i.field)
    }

    pub fn from_key(key: &str) -> Option<Field> {
        let k = key.to_ascii_lowercase();
        FIELDS
            .iter()
            .find(|i| i.key == k || i.aliases.contains(&k.as_str()))
            .map(|i| i.field)
    }

    pub fn kind(self) -> Kind {
        self.info().kind
    }

    pub fn text<'a>(self, t: &Track<'a>) -> Cow<'a, str> {
        let r = t.rec;
        match self {
            Field::Title => Cow::Borrowed(t.title()),
            Field::Artist => display(t.artist()),
            Field::AlbumArtist => display(t.album_artist()),
            Field::Album => Cow::Borrowed(t.album()),
            Field::Genre => display(t.genre()),
            Field::Composer => display(t.text(r.composer)),
            Field::Comment => Cow::Borrowed(t.text(r.comment)),
            Field::Path => Cow::Borrowed(t.location()),
            Field::Folder => Cow::Borrowed(parent(t.location())),
            Field::Format => Cow::Borrowed(r.format.name()),
            Field::Art => Cow::Borrowed(match r.art {
                crate::library::Art::None => "none",
                crate::library::Art::Embedded => "embedded",
                crate::library::Art::Folder => "folder",
            }),
            Field::MusicBrainz => Cow::Borrowed(t.text(r.mb_track)),
            Field::Year => nonzero(r.year),
            Field::Track => nonzero(r.track),
            Field::Disc => nonzero(r.disc),
            Field::Length => {
                if r.duration_ms == 0 {
                    Cow::Borrowed("")
                } else {
                    Cow::Owned(clock(f64::from(r.duration_ms) / 1000.0))
                }
            }
            Field::Bitrate => nonzero(r.bitrate),
            Field::SampleRate => {
                if r.sample_rate == 0 {
                    Cow::Borrowed("")
                } else {
                    Cow::Owned(format!("{} kHz", f64::from(r.sample_rate) / 1000.0))
                }
            }
            Field::BitDepth => nonzero(r.bit_depth),
            Field::Channels => nonzero(r.channels),
            Field::Size => {
                if r.size == 0 {
                    Cow::Borrowed("")
                } else {
                    Cow::Owned(bytes(r.size))
                }
            }
            Field::Rating => Cow::Borrowed(stars(r.rating.get())),
            Field::Plays => nonzero(r.plays.get()),
            Field::LastPlayed => date(r.last_played.get()),
            Field::Added => date(r.added),
            Field::Modified => date(i64::try_from(r.mtime).unwrap_or(0)),
            Field::Gain => match r.gain(false) {
                Some(g) => Cow::Owned(format!("{g:+.1} dB")),
                None => Cow::Borrowed(""),
            },
        }
    }

    pub fn number(self, t: &Track<'_>) -> Option<f64> {
        let r = t.rec;
        let n = |v: u32| (v != 0).then_some(f64::from(v));
        match self {
            Field::Year => n(r.year),
            Field::Track => n(r.track),
            Field::Disc => n(r.disc),
            Field::Length => n(r.duration_ms).map(|ms| ms / 1000.0),
            Field::Bitrate => n(r.bitrate),
            Field::SampleRate => n(r.sample_rate),
            Field::BitDepth => n(r.bit_depth),
            Field::Channels => n(r.channels),
            Field::Size => (r.size != 0).then_some(r.size as f64),
            Field::Rating => Some(f64::from(r.rating.get()) / 2.0),
            Field::Plays => Some(f64::from(r.plays.get())),
            Field::LastPlayed => (r.last_played.get() != 0).then_some(r.last_played.get() as f64),
            Field::Added => (r.added != 0).then_some(r.added as f64),
            Field::Modified => (r.mtime != 0).then_some(r.mtime as f64),
            Field::Gain => r.gain(false).map(f64::from),
            _ => None,
        }
    }

    pub fn sort_text(self, t: &Track<'_>) -> String {
        let r = t.rec;
        let sorted = |own: &str, sort: crate::library::StrId| -> String {
            let s = t.text(sort);
            (if s.is_empty() { own } else { s }).to_lowercase()
        };
        match self {
            Field::Title => sorted(t.title(), r.title_sort),
            Field::Artist => sorted(t.artist(), r.artist_sort),
            Field::AlbumArtist => sorted(t.album_artist(), r.album_artist_sort),
            Field::Album => sorted(t.album(), r.album_sort),
            _ => self.text(t).to_lowercase(),
        }
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn nonzero(v: u32) -> Cow<'static, str> {
    if v == 0 {
        Cow::Borrowed("")
    } else {
        Cow::Owned(v.to_string())
    }
}

pub fn stars(rating: u32) -> &'static str {
    const BARS: [&str; 6] = ["", "★", "★★", "★★★", "★★★★", "★★★★★"];
    BARS.get((rating / 2) as usize).copied().unwrap_or("")
}

fn date(unix: i64) -> Cow<'static, str> {
    if unix == 0 {
        Cow::Borrowed("")
    } else {
        Cow::Owned(format_date(unix))
    }
}

pub fn parse_date(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let y: i32 = parts.next()?.parse().ok()?;
    let m: u8 = parts.next().map_or(Some(1), |p| p.parse().ok())?;
    let d: u8 = parts.next().map_or(Some(1), |p| p.parse().ok())?;
    locale::local_to_unix_at(CivilDate::new(y, m, d)?, 0, 0, 0)
}
