use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/fonts.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub fonts: Fonts,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Fonts {
    pub sample: String,
    pub size: u32,
    pub mode: String,
    pub cell_px: u32,
    pub disabled: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Waterfall,
    Paragraph,
    Single,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Waterfall, Mode::Paragraph, Mode::Single];

    pub fn parse(s: &str) -> Mode {
        match s {
            "paragraph" => Mode::Paragraph,
            "single" => Mode::Single,
            _ => Mode::Waterfall,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Waterfall => "Waterfall",
            Mode::Paragraph => "Paragraph",
            Mode::Single => "Single line",
        }
    }
}
