use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_playback::{Gapless, Options, ReplayGain};
use rot_plex::Quality;
use rot_ui::KeyMap;
use serde::Deserialize;

use crate::field::Field;

pub const SCHEMA: &str = include_str!("../data/music.schema.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub library: Library,
    pub view: View,
    pub playback: Playback,
    pub plex: Plex,
    pub keys: KeyMap,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Library {
    pub folders: Vec<String>,
    pub watch: bool,
    pub write_ratings: bool,
    pub rename_template: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct View {
    pub columns: Vec<String>,
    pub facets: Vec<String>,
    pub facets_shown: bool,
    pub sidebar_shown: bool,
    pub sort: String,
    pub sort_descending: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Playback {
    pub volume: u32,
    pub replaygain: String,
    pub preamp: f64,
    pub gapless: String,
    pub exclusive: bool,
    pub device: String,
    pub seek_step: u32,
    pub count_after: u32,
    pub mpv: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Plex {
    pub quality: String,
    pub report_progress: bool,
    pub download_limit: u64,
}

fn fields(keys: &[String]) -> Vec<Field> {
    let mut out: Vec<Field> = Vec::new();
    for f in keys.iter().filter_map(|k| Field::from_key(k)) {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

pub fn gain_mode(name: &str) -> ReplayGain {
    match name {
        "off" => ReplayGain::Off,
        "album" => ReplayGain::Album,
        _ => ReplayGain::Track,
    }
}

impl Config {
    pub fn columns(&self) -> Vec<Field> {
        let chosen = fields(&self.view.columns);
        if chosen.is_empty() {
            crate::field::FIELDS
                .iter()
                .filter(|i| i.default_on)
                .map(|i| i.field)
                .collect()
        } else {
            chosen
        }
    }

    pub fn facets(&self) -> Vec<Field> {
        fields(&self.view.facets)
    }

    pub fn sort_field(&self) -> Field {
        Field::from_key(&self.view.sort).unwrap_or(Field::AlbumArtist)
    }

    pub fn quality(&self) -> Quality {
        self.plex
            .quality
            .parse::<u32>()
            .map_or(Quality::Original, Quality::Capped)
    }

    pub fn album_gain(&self) -> bool {
        self.playback.replaygain == "album"
    }

    pub fn download_limit_bytes(&self) -> u64 {
        self.plex.download_limit << 30
    }

    pub fn player_options(&self) -> Options {
        let p = &self.playback;
        Options {
            volume: p.volume,
            hwdec: "no".to_owned(),
            resume: false,
            state_dir: rot_sys::fsutil::xdg_state_home()
                .map(|s| s.join("rot/music"))
                .unwrap_or_default(),
            screenshot_dir: PathBuf::new(),
            mpv_config: false,
            extra: p.mpv.clone(),
            replaygain: gain_mode(&p.replaygain),
            preamp_db: p.preamp,
            gapless: match p.gapless.as_str() {
                "off" => Gapless::Off,
                "always" => Gapless::Always,
                _ => Gapless::Weak,
            },
            exclusive: p.exclusive,
            device: p.device.clone(),
        }
    }

    pub fn library_folders(&self) -> Vec<PathBuf> {
        if self.library.folders.is_empty() {
            vec![music_dir()]
        } else {
            self.library.folders.iter().map(PathBuf::from).collect()
        }
    }
}

fn music_dir() -> PathBuf {
    let home = rot_sys::fsutil::home().unwrap_or_default();
    let text = rot_sys::fsutil::xdg_config_home()
        .ok()
        .and_then(|c| rot_sys::fsutil::read_capped(&c.join("user-dirs.dirs"), 1 << 20).ok())
        .unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once('=')?;
            (k.trim() == "XDG_MUSIC_DIR").then(|| v.trim().trim_matches('"').to_owned())
        })
        .find_map(|v| match v.strip_prefix("$HOME") {
            Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
            None => v.starts_with('/').then(|| PathBuf::from(v)),
        })
        .unwrap_or_else(|| home.join("Music"))
}
