use rot_ui::{KeyMap, Paper};
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/sticky.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub sticky: Sticky,

    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Sticky {
    pub paper: Paper,
    pub float: bool,
    pub translucent: bool,
}
