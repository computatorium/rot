use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_ui::KeyMap;
use serde::Deserialize;

pub const SCHEMA: &str = include_str!("../data/media.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub player: Player,
    pub library: Library,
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
pub struct Library {
    pub folders: Vec<String>,
}

impl Config {
    pub fn screenshot_dir(&self) -> PathBuf {
        if !self.player.screenshot_dir.is_empty() {
            return PathBuf::from(&self.player.screenshot_dir);
        }
        user_dir("PICTURES", "Pictures").join("Screenshots")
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

    pub fn library_folders(&self) -> Vec<PathBuf> {
        if self.library.folders.is_empty() {
            vec![user_dir("MUSIC", "Music")]
        } else {
            self.library.folders.iter().map(PathBuf::from).collect()
        }
    }
}

fn user_dir(key: &str, fallback: &str) -> PathBuf {
    let home = rot_sys::fsutil::home().unwrap_or_default();
    let text = rot_sys::fsutil::xdg_config_home()
        .ok()
        .and_then(|c| rot_sys::fsutil::read_capped(&c.join("user-dirs.dirs"), 1 << 20).ok())
        .unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            let name = k.trim().strip_prefix("XDG_")?.strip_suffix("_DIR")?;
            (name == key).then(|| v.trim().trim_matches('"').to_string())
        })
        .find_map(|v| match v.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None => v.starts_with('/').then(|| PathBuf::from(v)),
        })
        .unwrap_or_else(|| home.join(fallback))
}
