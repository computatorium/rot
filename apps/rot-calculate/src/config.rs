use rot_ui::KeyMap;
use serde::Deserialize;

use crate::engine::{Angle, Opts};
use crate::num::Notation;

pub const SCHEMA: &str = include_str!("../data/calculate.schema.toml");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Basic,
    Scientific,
    Programmer,
    Financial,
}

impl Mode {
    pub const ALL: [Mode; 4] = [
        Mode::Basic,
        Mode::Scientific,
        Mode::Programmer,
        Mode::Financial,
    ];

    pub fn parse(s: &str) -> Mode {
        match s {
            "scientific" => Mode::Scientific,
            "programmer" => Mode::Programmer,
            "financial" => Mode::Financial,
            _ => Mode::Basic,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Mode::Basic => "basic",
            Mode::Scientific => "scientific",
            Mode::Programmer => "programmer",
            Mode::Financial => "financial",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Basic => "Basic",
            Mode::Scientific => "Scientific",
            Mode::Programmer => "Programmer",
            Mode::Financial => "Financial",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub calc: Calc,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Calc {
    pub mode: String,
    pub angle: String,
    pub base: String,
    pub word_size: String,
    pub signed: bool,
    pub digits: usize,
    pub precision: usize,
    pub notation: String,
    pub keypad: bool,
    pub history: bool,
    pub history_max: usize,
}

impl Default for Calc {
    fn default() -> Self {
        Calc {
            mode: "basic".into(),
            angle: "degrees".into(),
            base: "dec".into(),
            word_size: "64".into(),
            signed: true,
            digits: 12,
            precision: 60,
            notation: "auto".into(),
            keypad: false,
            history: true,
            history_max: 500,
        }
    }
}

pub fn angle(s: &str) -> Angle {
    match s {
        "radians" => Angle::Radians,
        "gradians" => Angle::Gradians,
        _ => Angle::Degrees,
    }
}

pub fn notation(s: &str) -> Notation {
    match s {
        "scientific" => Notation::Scientific,
        "engineering" => Notation::Engineering,
        _ => Notation::Auto,
    }
}

pub fn radix(s: &str) -> u32 {
    match s {
        "hex" => 16,
        "oct" => 8,
        "bin" => 2,
        _ => 10,
    }
}

impl Calc {
    pub fn opts(&self, mode: Mode) -> Opts {
        Opts {
            angle: angle(&self.angle),
            bits: self.word_size.parse().unwrap_or(64),
            signed: self.signed,
            digits: self.digits,
            notation: notation(&self.notation),
            base: radix(&self.base),
            programmer: mode == Mode::Programmer,
        }
    }

    pub fn precision(&self) -> usize {
        self.precision.max(self.digits + 4)
    }
}
