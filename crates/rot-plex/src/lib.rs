#![forbid(unsafe_code)]
pub mod cache;
pub mod client;
pub mod discovery;
pub mod error;
mod http;
pub mod model;
pub mod server;
pub mod signin;
pub mod store;
pub mod stream;

pub use cache::DownloadCache;
pub use client::Client;
pub use discovery::{Connection, Route, Server};
pub use error::{PlexError, Result};
pub use model::{
    Library, LibraryKind, MediaKind, Metadata, Page, PlayState, Rating, RatingKey, Stream,
    StreamKind,
};
pub use server::{PlayQueue, Session, Sort, Timeline};
pub use stream::{
    AUDIO_QUALITIES, AudioPart, Choice, Delivery, Plan, Quality, VIDEO_QUALITIES, VideoQuality,
    video_quality,
};
