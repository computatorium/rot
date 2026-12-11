mod rec;
pub mod scan;
mod store;
mod strings;
pub mod user;

use std::sync::Arc;

pub use rec::{Art, Format, Rec, Stamp, Tally};
use rot_playback::{AUDIO_EXTENSIONS, PLAYLIST_EXTENSIONS};
pub use store::{load, save};
pub use strings::{Interner, StrId, Strings};

pub const MULTI: char = '\u{1f}';

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackId(pub u32);

#[derive(Clone, Debug, Default)]
pub struct Library {
    pub strings: Strings,
    pub recs: Vec<Rec>,
}

pub type Shared = Arc<Library>;

#[derive(Clone, Copy)]
pub struct Track<'a> {
    pub lib: &'a Library,
    pub id: TrackId,
    pub rec: &'a Rec,
}

impl Library {
    pub fn len(&self) -> usize {
        self.recs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recs.is_empty()
    }

    pub fn track(&self, id: TrackId) -> Option<Track<'_>> {
        Some(Track {
            lib: self,
            id,
            rec: self.recs.get(id.0 as usize)?,
        })
    }

    pub fn tracks(&self) -> impl Iterator<Item = Track<'_>> {
        self.recs.iter().enumerate().map(|(i, rec)| Track {
            lib: self,
            id: TrackId(i as u32),
            rec,
        })
    }
}

impl<'a> Track<'a> {
    pub fn text(&self, id: StrId) -> &'a str {
        self.lib.strings.get(id)
    }

    pub fn location(&self) -> &'a str {
        self.text(self.rec.location)
    }

    pub fn title(&self) -> &'a str {
        self.text(self.rec.title)
    }

    pub fn artist(&self) -> &'a str {
        self.text(self.rec.artist)
    }

    pub fn album_artist(&self) -> &'a str {
        let a = self.text(self.rec.album_artist);
        if a.is_empty() { self.artist() } else { a }
    }

    pub fn album(&self) -> &'a str {
        self.text(self.rec.album)
    }

    pub fn genre(&self) -> &'a str {
        self.text(self.rec.genre)
    }
}

pub fn values(joined: &str) -> impl Iterator<Item = &str> {
    joined.split(MULTI).filter(|v| !v.is_empty())
}

pub fn display(joined: &str) -> std::borrow::Cow<'_, str> {
    if joined.contains(MULTI) {
        std::borrow::Cow::Owned(joined.replace(MULTI, "; "))
    } else {
        std::borrow::Cow::Borrowed(joined)
    }
}

pub fn is_audio(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| Format::from_extension(&e.to_string_lossy()).is_some())
}

pub fn open_patterns() -> Vec<String> {
    AUDIO_EXTENSIONS
        .iter()
        .chain(PLAYLIST_EXTENSIONS.iter())
        .chain(["cue"].iter())
        .map(|e| format!("*.{e}"))
        .collect()
}
