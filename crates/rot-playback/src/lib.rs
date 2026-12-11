#![forbid(unsafe_code)]
pub mod mpris;
pub mod player;

pub use player::{Add, Gapless, Options, Player, ReplayGain};

pub const AUDIO_EXTENSIONS: [&str; 20] = [
    "flac", "mp3", "mp2", "aac", "m4a", "mp4", "opus", "ogg", "oga", "wav", "wave", "aiff", "aif",
    "aifc", "wv", "ape", "dsf", "dff", "wma", "mka",
];

pub const VIDEO_EXTENSIONS: [&str; 16] = [
    "mkv", "mp4", "webm", "avi", "mov", "wmv", "flv", "m4v", "mpg", "mpeg", "ts", "m2ts", "ogv",
    "3gp", "vob", "mts",
];

pub const PLAYLIST_EXTENSIONS: [&str; 3] = ["m3u", "m3u8", "pls"];
