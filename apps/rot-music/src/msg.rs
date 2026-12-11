use rot_plex::{Library as PlexLibrary, Metadata, Pin, PlayQueue, Server, Session};
use rot_sys::secret::Secret;

use crate::library::Library;
use crate::library::scan::Progress;
use crate::view::Bucket;

pub struct LibraryLoaded {
    pub user: crate::library::user::UserData,
    pub note: Option<String>,
    pub lib: Library,
    pub ranks: Vec<u32>,
}

pub struct LibraryScanned {
    pub lib: Library,
    pub ranks: Vec<u32>,
    pub dirs: Vec<std::path::PathBuf>,
    pub changed: usize,
    pub removed: usize,
    pub save_error: Option<String>,
    pub offline: Vec<std::path::PathBuf>,
    pub truncated: bool,
}

pub struct ScanProgress(pub Progress);

pub struct Computed {
    pub generation: u64,
    pub rows: Vec<u32>,
    pub buckets: Vec<Vec<Bucket>>,
}

pub struct CoverReady {
    pub key: u64,
    pub frame: Option<rot_codec::Frame>,
    pub path: Option<std::path::PathBuf>,
}

pub struct Said(pub Result<String, String>);

pub struct WatchBatch;

pub struct PlexPin(pub Result<Pin, String>);

pub struct PlexPoll {
    pub generation: u64,
    pub outcome: Result<Option<Secret>, String>,
}

pub struct PlexPollDue(pub u64);

pub struct PlexToken(pub Result<Option<Secret>, String>);

pub struct PlexServers(pub Result<Vec<Server>, String>);

pub struct PlexConnected {
    pub server: String,
    pub result: Result<(Session, Vec<PlexLibrary>, Vec<Metadata>), String>,
}

pub struct PlexCached {
    pub machine: String,
    pub library: String,
    pub lib: Library,
    pub ranks: Vec<u32>,
}

pub struct PlexFetched {
    pub machine: String,
    pub library: String,
    pub result: Result<(Library, Vec<u32>), String>,
}

pub struct PlexPlaylists {
    pub machine: String,
    pub result: Result<Vec<Metadata>, String>,
}

pub struct PlexDownloaded {
    pub done: usize,
    pub failed: usize,
    pub used: u64,
}

pub struct PlexPlaylistItems {
    pub corpus: usize,
    pub title: String,
    pub result: Result<Vec<Metadata>, String>,
}

pub struct PlexQueue {
    pub place: crate::app::Place,
    pub server: String,
    pub result: Result<PlayQueue, String>,
}

pub struct PlexSimilar {
    pub server: String,
    pub result: Result<Vec<Metadata>, String>,
}

pub struct TimelineTick(pub u64);

pub struct FilesChanged {
    pub done: usize,
    pub failed: Vec<String>,
    pub rescan: bool,
    pub moved: Vec<(String, String)>,
}

pub struct UserSave(pub u64);
