use std::path::PathBuf;

use rot_capture::media::{AudioCodec, Container, ImageFormat, Quality, VideoCodec};
use rot_sys::v4l2::Want;
use rot_ui::KeyMap;
use serde::{Deserialize, Deserializer};

use crate::filters::Filter;

pub const SCHEMA: &str = include_str!("../data/camera.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub camera: Camera,
    pub shot: Shot,
    pub video: Video,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Camera {
    pub device: String,
    pub resolution: Resolution,
    pub mirror: bool,
    pub filter: Pick,
    pub strength: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Shot {
    pub mode: Mode,
    pub countdown: u32,
    pub flash: bool,
    pub format: ImageFormat,
    pub quality: u8,
    pub folder: String,
    pub filename: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Video {
    pub container: Container,
    pub quality: Quality,
    pub microphone: bool,
    pub folder: String,
    pub filename: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Photo,
    Burst,
    Video,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Photo, Mode::Burst, Mode::Video];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Photo => "Photo",
            Mode::Burst => "Burst",
            Mode::Video => "Video",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::Photo => "photo",
            Mode::Burst => "burst",
            Mode::Video => "video",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resolution {
    #[default]
    Auto,
    Size(u32, u32),
}

impl Resolution {
    pub fn want(self) -> Want {
        match self {
            Resolution::Auto => Want::Best,
            Resolution::Size(w, h) => Want::Size(w, h),
        }
    }

    pub fn parse(text: &str) -> Resolution {
        let size = text.split_once('x').and_then(|(w, h)| {
            Some(Resolution::Size(
                w.trim().parse().ok()?,
                h.trim().parse().ok()?,
            ))
        });
        size.unwrap_or(Resolution::Auto)
    }
}

impl<'de> Deserialize<'de> for Resolution {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Resolution, D::Error> {
        Ok(Resolution::parse(&String::deserialize(d)?))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Pick(pub Option<&'static Filter>);

impl PartialEq for Pick {
    fn eq(&self, other: &Pick) -> bool {
        self.0.map(|f| f.id) == other.0.map(|f| f.id)
    }
}

impl<'de> Deserialize<'de> for Pick {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Pick, D::Error> {
        Ok(Pick(Filter::find(&String::deserialize(d)?)))
    }
}

fn folder(configured: &str, key: &str, fallback: &str) -> PathBuf {
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    let home = rot_sys::fsutil::home().unwrap_or_else(|_| PathBuf::from("/"));
    rot_sys::fsutil::user_dir(key)
        .unwrap_or_else(|| home.join(fallback))
        .join("Camera")
}

impl Shot {
    pub fn dir(&self) -> PathBuf {
        folder(&self.folder, "PICTURES", "Pictures")
    }
}

impl Video {
    pub fn dir(&self) -> PathBuf {
        folder(&self.folder, "VIDEOS", "Videos")
    }

    pub fn codecs(&self) -> (VideoCodec, AudioCodec) {
        match self.container {
            Container::Webm => (VideoCodec::Vp9, AudioCodec::Opus),
            _ => (VideoCodec::H264, AudioCodec::Aac),
        }
    }
}
