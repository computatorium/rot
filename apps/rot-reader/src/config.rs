use rot_ui::{Fit, KeyMap};
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/reader.schema.toml");

pub const ZOOM_FIT_WIDTH: &str = "fit-width";
pub const ZOOM_FIT_PAGE: &str = "fit-page";
pub const EM_STEP: f32 = 1.0;
pub const EM_MIN: f32 = 6.0;
pub const EM_MAX: f32 = 36.0;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub reader: Reader,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Reader {
    pub layout: String,
    pub dual: bool,
    pub dual_first_single: bool,
    pub zoom: String,
    pub sidebar: bool,
    pub night: bool,
    pub reflow_em: f32,
    pub cache_mb: u32,
    pub restore_position: bool,
}

impl Config {
    pub fn fit(&self) -> Option<Fit> {
        parse_fit(&self.reader.zoom)
    }

    pub fn paged(&self) -> bool {
        self.reader.layout == "single"
    }

    pub fn cache_bytes(&self) -> usize {
        (self.reader.cache_mb.max(1) as usize) << 20
    }
}

pub fn parse_fit(s: &str) -> Option<Fit> {
    match s {
        ZOOM_FIT_PAGE => Some(Fit::Fill),
        ZOOM_FIT_WIDTH => Some(Fit::Width),
        other => other
            .parse::<f32>()
            .ok()
            .filter(|p| p.is_finite() && *p > 0.0)
            .map(|p| Fit::Zoom(p / 100.0)),
    }
}
