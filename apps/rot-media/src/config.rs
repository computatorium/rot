use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/media.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub player: Player,
    pub plex: Plex,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Player {
    pub volume: u32,
    pub hwdec: String,
    pub resume: bool,
    pub seek_step: u32,
    pub seek_step_large: u32,
    pub autohide_ms: u32,
    pub screenshot_dir: String,
    pub mpv_config: bool,
    pub mpv: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Plex {
    pub quality: String,
    pub allow_plain_http: bool,
}

impl Config {
    pub fn screenshot_dir(&self) -> PathBuf {
        if !self.player.screenshot_dir.is_empty() {
            return PathBuf::from(&self.player.screenshot_dir);
        }
        rot_sys::fsutil::user_dir("PICTURES")
            .unwrap_or_else(|| rot_sys::fsutil::home().unwrap_or_default().join("Pictures"))
            .join("Screenshots")
    }

    pub fn player_options(&self) -> Result<rot_playback::Options, String> {
        let p = &self.player;
        let state_dir = rot_sys::fsutil::xdg_state_home()
            .map(|s| s.join("rot/media"))
            .map_err(|e| format!("{e:#}"))?;
        Ok(rot_playback::Options {
            volume: p.volume,
            hwdec: p.hwdec.clone(),
            resume: p.resume,
            state_dir,
            screenshot_dir: self.screenshot_dir(),
            mpv_config: p.mpv_config,
            extra: p.mpv.clone(),
            option_prefix: "player.mpv.",
            ..rot_playback::Options::default()
        })
    }
}
