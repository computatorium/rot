use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use rot_ui::{KeyDef, KeyMap};
use serde::Deserialize;

pub const COMPONENT: rot_core::config::LegacyComponent<'static> =
    rot_core::config::LegacyComponent {
        name: "media",
        schema: 1,

        migrations: &[|_| {}],
    };

pub const FILE: &str = "media.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub player: Player,
    pub library: Library,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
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

impl Default for Player {
    fn default() -> Self {
        Player {
            volume: 100,
            hwdec: "auto-safe".into(),
            resume: true,
            seek_step: 5,
            seek_step_large: 60,
            autohide_ms: 2000,
            screenshot_dir: String::new(),
            mpv_config: false,
            mpv: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Library {
    pub folders: Vec<String>,
}

pub const KEYS: &[KeyDef] = &[
    KeyDef::focused("play_pause", "Space"),
    KeyDef::focused("seek_forward", "Right"),
    KeyDef::focused("seek_back", "Left"),
    KeyDef::focused("seek_forward_large", "Up"),
    KeyDef::focused("seek_back_large", "Down"),
    KeyDef::global("next", "Ctrl+Right"),
    KeyDef::global("previous", "Ctrl+Left"),
    KeyDef::global("fullscreen", "F11"),
    KeyDef::focused("mute", "m"),
    KeyDef::global("volume_up", "Ctrl+Up"),
    KeyDef::global("volume_down", "Ctrl+Down"),
    KeyDef::focused("frame_step", "."),
    KeyDef::focused("frame_back", ","),
    KeyDef::focused("speed_up", "]"),
    KeyDef::focused("speed_down", "["),
    KeyDef::focused("speed_reset", "Backspace"),
    KeyDef::focused("subtitle_next", "j"),
    KeyDef::focused("audio_next", "Shift+j"),
    KeyDef::focused("ab_loop", "l"),
    KeyDef::focused("screenshot", "s"),
    KeyDef::global("open", "Ctrl+O"),
    KeyDef::global("open_folder", "Ctrl+Shift+O"),
    KeyDef::global("open_url", "Ctrl+U"),
    KeyDef::global("add_subtitle", "Ctrl+Shift+S"),
    KeyDef::global("page.now", "Ctrl+1"),
    KeyDef::global("page.queue", "Ctrl+2"),
    KeyDef::global("page.albums", "Ctrl+3"),
    KeyDef::global("page.artists", "Ctrl+4"),
    KeyDef::global("page.tracks", "Ctrl+5"),
    KeyDef::global("page.genres", "Ctrl+6"),
    KeyDef::focused("remove", "Delete"),
    KeyDef::focused("move_up", "Alt+Up"),
    KeyDef::focused("move_down", "Alt+Down"),
];

impl Config {
    pub fn validate(&self) -> Result<()> {
        let p = &self.player;
        if p.volume > 150 {
            bail!("player.volume: {} is outside 0..=150", p.volume);
        }
        if p.hwdec.trim().is_empty() {
            bail!("player.hwdec: empty (use \"no\" to disable)");
        }
        for (key, v) in [
            ("seek_step", p.seek_step),
            ("seek_step_large", p.seek_step_large),
        ] {
            if !(1..=3600).contains(&v) {
                bail!("player.{key}: {v} is outside 1..=3600");
            }
        }
        if !(200..=60_000).contains(&p.autohide_ms) {
            bail!(
                "player.autohide_ms: {} is outside 200..=60000",
                p.autohide_ms
            );
        }
        Ok(())
    }

    pub fn screenshot_dir(&self) -> PathBuf {
        if !self.player.screenshot_dir.is_empty() {
            return PathBuf::from(&self.player.screenshot_dir);
        }
        user_dir("PICTURES", "Pictures").join("Screenshots")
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

pub fn load() -> Result<Config> {
    let c: Config = rot_core::config::load_legacy_component(&COMPONENT)?;
    c.validate()?;
    Ok(c)
}
