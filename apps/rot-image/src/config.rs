use rot_ui::{Backdrop, Fit, KeyMap, Wheel};
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/image.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub image: Image,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Image {
    pub fit: String,
    pub sort: String,
    pub sort_desc: bool,
    pub background: String,
    pub smooth_zoom: bool,
    pub keep_zoom: bool,
    pub wheel: String,
    pub max_megapixels: u32,
    pub slideshow_secs: u32,
    pub jpeg_quality: u8,
    pub filmstrip: bool,
    pub info: bool,
    #[serde(rename = "loop")]
    pub wrap: bool,
    pub cache_mb: u32,
    pub confirm_trash: bool,
}

impl Config {
    pub fn fit(&self) -> Fit {
        match self.image.fit.as_str() {
            "width" => Fit::Width,
            "height" => Fit::Height,
            "fill" => Fit::Fill,
            "actual" => Fit::Actual,
            _ => Fit::Window,
        }
    }

    pub fn backdrop(&self) -> Backdrop {
        match self.image.background.as_str() {
            "sunken" => Backdrop::Sunken,
            "checker" => Backdrop::Checker,
            _ => Backdrop::Plain,
        }
    }

    pub fn wheel(&self) -> Wheel {
        match self.image.wheel.as_str() {
            "zoom" => Wheel::Zoom,
            "pan" => Wheel::Pan,
            _ => Wheel::Navigate,
        }
    }

    pub fn max_pixels(&self) -> u64 {
        u64::from(self.image.max_megapixels) * 1_000_000
    }

    pub fn cache_bytes(&self) -> usize {
        (self.image.cache_mb as usize) << 20
    }
}
