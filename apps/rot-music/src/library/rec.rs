use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use super::strings::StrId;

macro_rules! live {
    ($name:ident, $atomic:ty, $value:ty) => {
        #[derive(Debug, Default)]
        pub struct $name($atomic);

        impl $name {
            pub fn new(v: $value) -> $name {
                $name(<$atomic>::new(v))
            }

            pub fn get(&self) -> $value {
                self.0.load(Ordering::Relaxed)
            }

            pub fn set(&self, v: $value) {
                self.0.store(v, Ordering::Relaxed);
            }

            pub fn as_mut(&mut self) -> &mut $value {
                self.0.get_mut()
            }
        }

        impl Clone for $name {
            fn clone(&self) -> $name {
                $name::new(self.get())
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &$name) -> bool {
                self.get() == other.get()
            }
        }
    };
}

live!(Tally, AtomicU32, u32);
live!(Stamp, AtomicI64, i64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Format {
    #[default]
    Other = 0,
    Flac,
    Mp3,
    Aac,
    Alac,
    Opus,
    Vorbis,
    Wav,
    Aiff,
    WavPack,
    Ape,
    Dsd,
    Wma,
    Matroska,
    Stream,
}

pub const FORMATS: [(Format, &str, &[&str]); 15] = [
    (Format::Other, "other", &[]),
    (Format::Flac, "flac", &["flac"]),
    (Format::Mp3, "mp3", &["mp3", "mp2"]),
    (Format::Aac, "aac", &["aac"]),
    (Format::Alac, "alac", &[]),
    (Format::Opus, "opus", &["opus"]),
    (Format::Vorbis, "vorbis", &["ogg", "oga"]),
    (Format::Wav, "wav", &["wav", "wave"]),
    (Format::Aiff, "aiff", &["aiff", "aif", "aifc"]),
    (Format::WavPack, "wavpack", &["wv"]),
    (Format::Ape, "ape", &["ape"]),
    (Format::Dsd, "dsd", &["dsf", "dff"]),
    (Format::Wma, "wma", &["wma"]),
    (Format::Matroska, "mka", &["mka"]),
    (Format::Stream, "stream", &[]),
];

impl Format {
    pub fn from_u32(v: u32) -> Format {
        FORMATS
            .iter()
            .map(|f| f.0)
            .find(|f| *f as u32 == v)
            .unwrap_or_default()
    }

    pub fn name(self) -> &'static str {
        FORMATS
            .iter()
            .find(|f| f.0 == self)
            .map_or("other", |f| f.1)
    }

    pub fn from_name(name: &str) -> Option<Format> {
        let n = name.to_ascii_lowercase();
        FORMATS
            .iter()
            .find(|f| f.1 == n || f.2.contains(&n.as_str()))
            .map(|f| f.0)
    }

    pub fn from_extension(ext: &str) -> Option<Format> {
        let e = ext.to_ascii_lowercase();
        if e == "m4a" || e == "mp4" {
            return Some(Format::Aac);
        }
        FORMATS
            .iter()
            .find(|f| f.2.contains(&e.as_str()))
            .map(|f| f.0)
    }

    pub fn lossless(self) -> bool {
        matches!(
            self,
            Format::Flac
                | Format::Alac
                | Format::Wav
                | Format::Aiff
                | Format::WavPack
                | Format::Ape
                | Format::Dsd
        )
    }
}

pub const AUDIO_EXTENSIONS: [&str; 20] = [
    "flac", "mp3", "mp2", "aac", "m4a", "mp4", "opus", "ogg", "oga", "wav", "wave", "aiff", "aif",
    "aifc", "wv", "ape", "dsf", "dff", "wma", "mka",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum Art {
    #[default]
    None = 0,
    Embedded,
    Folder,
}

impl Art {
    pub fn from_u32(v: u32) -> Art {
        match v {
            1 => Art::Embedded,
            2 => Art::Folder,
            _ => Art::None,
        }
    }
}

pub trait Words {
    fn word(&mut self, v: &mut u32);

    fn wide(&mut self, v: &mut u64) {
        let mut lo = (*v & 0xffff_ffff) as u32;
        let mut hi = (*v >> 32) as u32;
        self.word(&mut lo);
        self.word(&mut hi);
        *v = u64::from(hi) << 32 | u64::from(lo);
    }

    fn signed(&mut self, v: &mut i64) {
        let mut u = *v as u64;
        self.wide(&mut u);
        *v = u as i64;
    }

    fn id(&mut self, v: &mut StrId) {
        self.word(&mut v.0);
    }

    fn real(&mut self, v: &mut f32) {
        let mut bits = v.to_bits();
        self.word(&mut bits);
        *v = f32::from_bits(bits);
    }
}

pub const NO_VALUE: f32 = f32::NAN;

#[derive(Clone, Debug, PartialEq)]
pub struct Rec {
    pub location: StrId,
    pub remote: StrId,
    pub art_ref: StrId,
    pub title: StrId,
    pub artist: StrId,
    pub album_artist: StrId,
    pub album: StrId,
    pub genre: StrId,
    pub composer: StrId,
    pub comment: StrId,
    pub title_sort: StrId,
    pub artist_sort: StrId,
    pub album_artist_sort: StrId,
    pub album_sort: StrId,
    pub mb_track: StrId,
    pub mb_album: StrId,
    pub mb_artist: StrId,
    pub mb_group: StrId,
    pub track: u32,
    pub track_total: u32,
    pub disc: u32,
    pub disc_total: u32,
    pub year: u32,
    pub duration_ms: u32,
    pub bitrate: u32,
    pub sample_rate: u32,
    pub bit_depth: u32,
    pub channels: u32,
    pub size: u64,
    pub mtime: u64,
    pub added: i64,
    pub format: Format,
    pub art: Art,
    pub gain_track: f32,
    pub gain_album: f32,
    pub peak_track: f32,
    pub peak_album: f32,
    pub rating: Tally,
    pub plays: Tally,
    pub last_played: Stamp,
}

impl Default for Rec {
    fn default() -> Rec {
        Rec {
            location: StrId(0),
            remote: StrId(0),
            art_ref: StrId(0),
            title: StrId(0),
            artist: StrId(0),
            album_artist: StrId(0),
            album: StrId(0),
            genre: StrId(0),
            composer: StrId(0),
            comment: StrId(0),
            title_sort: StrId(0),
            artist_sort: StrId(0),
            album_artist_sort: StrId(0),
            album_sort: StrId(0),
            mb_track: StrId(0),
            mb_album: StrId(0),
            mb_artist: StrId(0),
            mb_group: StrId(0),
            track: 0,
            track_total: 0,
            disc: 0,
            disc_total: 0,
            year: 0,
            duration_ms: 0,
            bitrate: 0,
            sample_rate: 0,
            bit_depth: 0,
            channels: 0,
            size: 0,
            mtime: 0,
            added: 0,
            format: Format::Other,
            art: Art::None,
            gain_track: NO_VALUE,
            gain_album: NO_VALUE,
            peak_track: NO_VALUE,
            peak_album: NO_VALUE,
            rating: Tally::default(),
            plays: Tally::default(),
            last_played: Stamp::default(),
        }
    }
}

impl Rec {
    pub fn walk(&mut self, w: &mut impl Words) {
        for id in self.strings_mut() {
            w.id(id);
        }
        for n in [
            &mut self.track,
            &mut self.track_total,
            &mut self.disc,
            &mut self.disc_total,
            &mut self.year,
            &mut self.duration_ms,
            &mut self.bitrate,
            &mut self.sample_rate,
            &mut self.bit_depth,
            &mut self.channels,
            self.rating.as_mut(),
            self.plays.as_mut(),
        ] {
            w.word(n);
        }
        w.wide(&mut self.size);
        w.wide(&mut self.mtime);
        w.signed(&mut self.added);
        w.signed(self.last_played.as_mut());
        let mut f = self.format as u32;
        w.word(&mut f);
        self.format = Format::from_u32(f);
        let mut a = self.art as u32;
        w.word(&mut a);
        self.art = Art::from_u32(a);
        for r in [
            &mut self.gain_track,
            &mut self.gain_album,
            &mut self.peak_track,
            &mut self.peak_album,
        ] {
            w.real(r);
        }
    }

    pub fn strings_mut(&mut self) -> [&mut StrId; 18] {
        [
            &mut self.location,
            &mut self.remote,
            &mut self.art_ref,
            &mut self.title,
            &mut self.artist,
            &mut self.album_artist,
            &mut self.album,
            &mut self.genre,
            &mut self.composer,
            &mut self.comment,
            &mut self.title_sort,
            &mut self.artist_sort,
            &mut self.album_artist_sort,
            &mut self.album_sort,
            &mut self.mb_track,
            &mut self.mb_album,
            &mut self.mb_artist,
            &mut self.mb_group,
        ]
    }

    pub fn gain(&self, album: bool) -> Option<f32> {
        let g = if album {
            self.gain_album
        } else {
            self.gain_track
        };
        (!g.is_nan()).then_some(g)
    }
}

pub struct Count(pub usize);

impl Words for Count {
    fn word(&mut self, _: &mut u32) {
        self.0 += 1;
    }
}

pub struct Put(pub Vec<u8>);

impl Words for Put {
    fn word(&mut self, v: &mut u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}

pub struct Take<'a>(pub &'a [u8]);

impl Words for Take<'_> {
    fn word(&mut self, v: &mut u32) {
        let (head, rest) = self.0.split_at_checked(4).unwrap_or((&[], &[]));
        *v = match <[u8; 4]>::try_from(head) {
            Ok(b) => u32::from_le_bytes(b),
            Err(_) => 0,
        };
        self.0 = rest;
    }
}
