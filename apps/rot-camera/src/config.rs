use std::path::PathBuf;

use anyhow::{Result, bail};

use rot_capture::media::{AudioCodec, Container, ImageFormat, Quality, VideoCodec};
use rot_sys::v4l2::Want;
use rot_ui::KeyMap;
use serde::{Deserialize, Deserializer};

use crate::filters::{FILTERS, Filter};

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
    pub const PRESETS: [(&'static str, &'static str, Resolution); 7] = [
        ("auto", "Highest available", Resolution::Auto),
        ("3840x2160", "3840 \u{d7} 2160", Resolution::Size(3840, 2160)),
        ("2560x1440", "2560 \u{d7} 1440", Resolution::Size(2560, 1440)),
        ("1920x1080", "1920 \u{d7} 1080", Resolution::Size(1920, 1080)),
        ("1280x720", "1280 \u{d7} 720", Resolution::Size(1280, 720)),
        ("960x540", "960 \u{d7} 540", Resolution::Size(960, 540)),
        ("640x480", "640 \u{d7} 480", Resolution::Size(640, 480)),
    ];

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

pub fn verify_schema() -> Result<()> {
    let schema = rot_core::schema::Schema::parse(SCHEMA).map_err(anyhow::Error::from)?;
    let offered = |path: &str| -> Vec<(String, String)> {
        match schema.key(path).map(|k| &k.ty) {
            Some(rot_core::schema::Ty::Choice(c)) => c.clone(),
            _ => Vec::new(),
        }
    };
    let filters: Vec<(String, String)> = std::iter::once(("none".to_string(), "None".to_string()))
        .chain(
            FILTERS
                .iter()
                .map(|f| (f.id.to_string(), f.name.to_string())),
        )
        .collect();
    if offered("camera.filter") != filters {
        bail!("camera.filter in the schema does not match the filter table");
    }
    let sizes: Vec<(String, String)> = Resolution::PRESETS
        .iter()
        .map(|p| (p.0.to_string(), p.1.to_string()))
        .collect();
    if offered("camera.resolution") != sizes {
        bail!("camera.resolution in the schema does not match the picture sizes");
    }
    Ok(())
}
