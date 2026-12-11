use std::fmt;

use serde::{Deserialize, Deserializer};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RatingKey(pub String);

impl RatingKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn path(&self) -> String {
        format!("/library/metadata/{}", self.0)
    }
}

impl fmt::Display for RatingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Loose {
    Text(String),
    Whole(i64),
}

impl<'de> Deserialize<'de> for RatingKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<RatingKey, D::Error> {
        Ok(RatingKey(match Loose::deserialize(d)? {
            Loose::Text(t) => t,
            Loose::Whole(n) => n.to_string(),
        }))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Movie,
    Show,
    Season,
    Episode,
    Artist,
    Album,
    Track,
    Playlist,
    Collection,
    Clip,
    #[default]
    #[serde(other)]
    Other,
}

impl MediaKind {
    pub fn type_id(self) -> Option<u8> {
        match self {
            MediaKind::Movie => Some(1),
            MediaKind::Show => Some(2),
            MediaKind::Season => Some(3),
            MediaKind::Episode => Some(4),
            MediaKind::Artist => Some(8),
            MediaKind::Album => Some(9),
            MediaKind::Track => Some(10),
            _ => None,
        }
    }

    pub fn is_audio(self) -> bool {
        matches!(
            self,
            MediaKind::Artist | MediaKind::Album | MediaKind::Track
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LibraryKind {
    Movie,
    Show,
    Music,
    #[default]
    Other,
}

impl LibraryKind {
    pub fn from_type(t: &str) -> LibraryKind {
        match t {
            "movie" => LibraryKind::Movie,
            "show" => LibraryKind::Show,
            "artist" => LibraryKind::Music,
            _ => LibraryKind::Other,
        }
    }

    pub fn item_kind(self) -> MediaKind {
        match self {
            LibraryKind::Movie => MediaKind::Movie,
            LibraryKind::Show => MediaKind::Show,
            LibraryKind::Music => MediaKind::Track,
            LibraryKind::Other => MediaKind::Other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Library {
    pub key: String,
    pub kind: LibraryKind,
    pub title: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RawDirectory {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stream {
    pub id: u64,
    pub stream_type: u8,
    pub codec: String,
    pub index: Option<u32>,
    pub selected: bool,
    pub default: bool,
    pub language: String,
    pub language_code: String,
    pub display_title: String,
    pub title: String,
    pub channels: Option<u32>,
    pub bit_depth: Option<u32>,
    pub sampling_rate: Option<u32>,
    pub bitrate: Option<u32>,
    pub key: String,
    pub format: String,
    pub loudness: Option<f64>,
    pub gain: Option<f64>,
    pub album_gain: Option<f64>,
    pub peak: Option<f64>,
    pub album_peak: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Video,
    Audio,
    Subtitle,
}

impl Stream {
    pub fn kind(&self) -> Option<StreamKind> {
        match self.stream_type {
            1 => Some(StreamKind::Video),
            2 => Some(StreamKind::Audio),
            3 => Some(StreamKind::Subtitle),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        if !self.display_title.is_empty() {
            self.display_title.clone()
        } else if !self.title.is_empty() {
            self.title.clone()
        } else if !self.language.is_empty() {
            self.language.clone()
        } else {
            format!("Stream {}", self.id)
        }
    }

    pub fn external(&self) -> bool {
        !self.key.is_empty()
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Part {
    pub id: u64,
    pub key: String,
    pub duration: u64,
    pub file: String,
    pub size: u64,
    pub container: String,
    #[serde(rename = "Stream")]
    pub streams: Vec<Stream>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Media {
    pub id: u64,
    pub duration: u64,
    pub bitrate: Option<u32>,
    pub audio_channels: Option<u32>,
    pub audio_codec: String,
    pub video_codec: String,
    pub video_resolution: String,
    pub container: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    #[serde(rename = "Part")]
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Station {
    pub key: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Tag {
    pub tag: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Metadata {
    pub rating_key: RatingKey,
    pub key: String,
    pub guid: String,
    #[serde(rename = "type")]
    pub kind: MediaKind,
    pub title: String,
    pub title_sort: String,
    pub original_title: String,
    pub parent_title: String,
    pub grandparent_title: String,
    pub parent_rating_key: RatingKey,
    pub grandparent_rating_key: RatingKey,
    pub parent_index: Option<u32>,
    pub index: Option<u32>,
    pub year: Option<u32>,
    pub summary: String,
    pub thumb: String,
    pub parent_thumb: String,
    pub grandparent_thumb: String,
    pub art: String,
    pub duration: u64,
    pub view_offset: u64,
    pub view_count: u32,
    pub last_viewed_at: i64,
    pub added_at: i64,
    pub user_rating: Option<f32>,
    pub leaf_count: u32,
    pub viewed_leaf_count: u32,
    pub child_count: u32,
    pub play_queue_item_id: Option<u64>,
    pub playlist_item_id: Option<u64>,
    pub originally_available_at: String,
    pub content_rating: String,
    #[serde(rename = "Media")]
    pub media: Vec<Media>,
    #[serde(rename = "Genre")]
    pub genres: Vec<Tag>,
    #[serde(rename = "Station")]
    pub stations: Vec<Station>,
}

impl Metadata {
    pub fn first_part(&self) -> Option<(&Media, &Part)> {
        let m = self.media.first()?;
        Some((m, m.parts.first()?))
    }

    pub fn watched(&self) -> bool {
        self.view_count > 0
    }

    pub fn album_artist(&self) -> &str {
        if self.grandparent_title.is_empty() {
            &self.original_title
        } else {
            &self.grandparent_title
        }
    }

    pub fn art_path(&self) -> &str {
        [&self.thumb, &self.parent_thumb, &self.grandparent_thumb]
            .into_iter()
            .find(|p| !p.is_empty())
            .map_or("", String::as_str)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Container {
    pub size: u32,
    pub total_size: Option<u32>,
    #[serde(rename = "Metadata")]
    pub metadata: Vec<Metadata>,
    #[serde(rename = "Directory")]
    pub directories: Vec<RawDirectory>,
    #[serde(rename = "Hub")]
    pub hubs: Vec<Hub>,
    #[serde(rename = "playQueueID")]
    pub play_queue_id: Option<u64>,
    pub play_queue_selected_item_id: Option<u64>,
    pub play_queue_version: Option<u64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hub {
    pub title: String,
    pub hub_identifier: String,
    #[serde(rename = "type")]
    pub kind: MediaKind,
    #[serde(rename = "Metadata")]
    pub metadata: Vec<Metadata>,
}

#[derive(Deserialize)]
pub struct Envelope {
    #[serde(rename = "MediaContainer")]
    pub container: Container,
}

#[derive(Clone, Debug)]
pub struct Page {
    pub items: Vec<Metadata>,
    pub total: u32,
    pub start: u32,
}

impl Page {
    pub fn complete(&self) -> bool {
        self.start as usize + self.items.len() >= self.total as usize
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RawConnection {
    pub protocol: String,
    pub address: String,
    pub port: u16,
    pub uri: String,
    pub local: bool,
    pub relay: bool,
    #[serde(rename = "IPv6")]
    pub ipv6: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RawResource {
    pub name: String,
    pub provides: String,
    pub client_identifier: String,
    pub access_token: Option<String>,
    pub owned: bool,
    pub connections: Vec<RawConnection>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RawPin {
    pub id: u64,
    pub code: String,
    pub auth_token: Option<String>,
    pub expires_in: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rating(u8);

impl Rating {
    pub const MAX: u8 = 10;

    pub fn new(tenths: u8) -> Option<Rating> {
        (tenths <= Rating::MAX).then_some(Rating(tenths))
    }

    pub fn from_stars(stars: u8) -> Option<Rating> {
        Rating::new(stars.checked_mul(2)?)
    }

    pub fn stars(self) -> u8 {
        self.0 / 2
    }

    pub fn raw(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    Buffering,
    Stopped,
}

impl PlayState {
    pub fn word(self) -> &'static str {
        match self {
            PlayState::Playing => "playing",
            PlayState::Paused => "paused",
            PlayState::Buffering => "buffering",
            PlayState::Stopped => "stopped",
        }
    }
}
