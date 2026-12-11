use std::path::PathBuf;

use clap::ValueEnum;
use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/capture.schema.toml");

const LEGACY_COMPONENT: &str = "wm";
const LEGACY_TABLE: &str = "screenshot";
const LEGACY_KEYS: [&str; 2] = ["folder", "copy"];

fn table_at(path: &std::path::Path) -> anyhow::Result<toml::Table> {
    Ok(match rot_sys::fsutil::read_opt(path)? {
        Some(text) => toml::from_str(&text)?,
        None => toml::Table::new(),
    })
}

pub fn adopt_legacy() -> anyhow::Result<()> {
    let wm = rot_core::config::user_file(LEGACY_COMPONENT)?;
    let Some(toml::Value::Table(old)) = table_at(&wm)?.remove(LEGACY_TABLE) else {
        return Ok(());
    };
    let mine = rot_core::config::user_file("capture")?;
    let current = table_at(&mine)?;
    let schema = rot_core::schema::Schema::parse(SCHEMA).map_err(anyhow::Error::from)?;
    let validate = rot_core::config::schema_validator(&schema, &[]);
    for key in LEGACY_KEYS {
        let path = format!("{LEGACY_TABLE}.{key}");
        if let Some(v) = old.get(key)
            && rot_core::config::lookup(&current, &path).is_none()
        {
            rot_core::config::set_key(&mine, &path, v.clone(), schema.version(), &validate)?;
        }
    }
    rot_core::config::unset_key(&wm, LEGACY_TABLE, &|_| Ok(()))?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub screenshot: Shots,
    pub recording: Recording,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Shots {
    pub folder: String,
    pub filename: String,
    pub format: ImageFormat,
    pub quality: u8,
    pub save: bool,
    pub copy: bool,
    pub cursor: bool,
    pub delay: u32,
    pub notify: bool,
    pub loupe: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Recording {
    pub folder: String,
    pub filename: String,
    pub container: Container,
    pub video_codec: VideoCodec,
    pub audio_codec: AudioCodec,
    pub frame_rate: u32,
    pub clip_width: u32,
    pub clip_frame_rate: u32,
    pub clip_length: u32,
    pub quality: Quality,
    pub encoder: Encoder,
    pub cursor: bool,
    pub system_audio: bool,
    pub system_volume: u32,
    pub microphone: bool,
    pub microphone_volume: u32,
    pub countdown: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
    Jxl,
    Avif,
    Heic,
    Qoi,
    Tiff,
    Bmp,
    Tga,
    Ppm,
}

impl ImageFormat {
    pub fn codec(self) -> rot_codec::Format {
        match self {
            ImageFormat::Png => rot_codec::Format::Png,
            ImageFormat::Jpeg => rot_codec::Format::Jpeg,
            ImageFormat::Webp => rot_codec::Format::WebP,
            ImageFormat::Jxl => rot_codec::Format::Jxl,
            ImageFormat::Avif => rot_codec::Format::Avif,
            ImageFormat::Heic => rot_codec::Format::Heic,
            ImageFormat::Qoi => rot_codec::Format::Qoi,
            ImageFormat::Tiff => rot_codec::Format::Tiff,
            ImageFormat::Bmp => rot_codec::Format::Bmp,
            ImageFormat::Tga => rot_codec::Format::Tga,
            ImageFormat::Ppm => rot_codec::Format::Pnm,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    #[default]
    Mp4,
    Mkv,
    Webm,
    Mov,
    Gif,
    Webp,
    Apng,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
    Vp9,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioCodec {
    #[default]
    Aac,
    Opus,
    Flac,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Small,
    #[default]
    Standard,
    High,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ValueEnum, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoder {
    #[default]
    Auto,
    Vaapi,
    Nvenc,
    Vulkan,
    Software,
}

fn folder(configured: &str, key: &str, fallback: &str, sub: &str) -> PathBuf {
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    let home = rot_sys::fsutil::home().unwrap_or_else(|_| PathBuf::from("/"));
    rot_sys::fsutil::user_dir(key)
        .unwrap_or_else(|| home.join(fallback))
        .join(sub)
}

impl Shots {
    pub fn dir(&self) -> PathBuf {
        folder(&self.folder, "PICTURES", "Pictures", "Screenshots")
    }
}

impl Recording {
    pub fn dir(&self) -> PathBuf {
        folder(&self.folder, "VIDEOS", "Videos", "Recordings")
    }
}
