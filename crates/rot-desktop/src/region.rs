use std::path::PathBuf;

use rot_core::locale::{CivilDate, DateStyle, Locale};
use rot_sys::process::run_tool;

pub const FORMAT_KEYS: [(&str, &str); 4] = [
    ("LC_TIME", "Dates and times"),
    ("LC_NUMERIC", "Numbers"),
    ("LC_MONETARY", "Currency"),
    ("LC_MEASUREMENT", "Measurements"),
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub language: String,
    pub console_keymap: String,
    pub x11_layout: String,
    pub locales: Vec<String>,
    pub layouts: Vec<String>,
    pub formats: Vec<(String, String)>,
}

pub fn parse_status(text: &str) -> (String, String, String) {
    let mut language = String::new();
    let mut keymap = String::new();
    let mut layout = String::new();
    for l in text.lines() {
        let l = l.trim();
        if let Some(v) = l.strip_prefix("System Locale:") {
            if let Some(lang) = v.trim().strip_prefix("LANG=") {
                language = lang.to_string();
            }
        } else if let Some(v) = l.strip_prefix("LANG=") {
            language = v.to_string();
        } else if let Some(v) = l.strip_prefix("VC Keymap:") {
            keymap = v.trim().to_string();
        } else if let Some(v) = l.strip_prefix("X11 Layout:") {
            layout = v.trim().to_string();
        }
    }
    (language, keymap, layout)
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

fn conf_path() -> Result<PathBuf, String> {
    rot_sys::fsutil::xdg_config_home()
        .map(|d| d.join("locale.conf"))
        .map_err(|e| format!("{e:#}"))
}

fn read_conf() -> Result<Vec<(String, String)>, String> {
    let text = rot_sys::fsutil::read_opt(&conf_path()?)
        .map_err(|e| format!("{e:#}"))?
        .unwrap_or_default();
    Ok(text
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        })
        .collect())
}

pub fn read() -> Result<Region, String> {
    let (language, console_keymap, x11_layout) = parse_status(&run_tool("localectl", &["status"])?);
    let conf = read_conf()?;
    Ok(Region {
        language,
        console_keymap,
        x11_layout,
        locales: lines(&run_tool("localectl", &["list-locales"]).unwrap_or_default()),
        layouts: lines(&run_tool("localectl", &["list-x11-keymap-layouts"]).unwrap_or_default()),
        formats: FORMAT_KEYS
            .iter()
            .map(|(k, _)| {
                let v = conf
                    .iter()
                    .find(|(ck, _)| ck == k)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                ((*k).to_string(), v)
            })
            .collect(),
    })
}

fn word(value: &str) -> Result<(), String> {
    let ok = !value.is_empty()
        && !value.starts_with('-')
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-' | ','));
    if ok {
        Ok(())
    } else {
        Err(format!("{value:?} is not a valid name"))
    }
}

pub fn set_language(locale: &str) -> Result<(), String> {
    word(locale)?;
    run_tool("localectl", &["set-locale", &format!("LANG={locale}")]).map(|_| ())
}

pub fn set_layout(layout: &str) -> Result<(), String> {
    word(layout)?;
    run_tool("localectl", &["set-x11-keymap", layout]).map(|_| ())
}

pub fn set_console_keymap(keymap: &str) -> Result<(), String> {
    word(keymap)?;
    run_tool("localectl", &["set-keymap", keymap]).map(|_| ())
}

pub fn set_format(key: &str, value: &str) -> Result<(), String> {
    if !FORMAT_KEYS.iter().any(|(k, _)| *k == key) {
        return Err(format!("{key} is not a format setting"));
    }
    if !value.is_empty() {
        word(value)?;
    }
    let mut conf = read_conf()?;
    conf.retain(|(k, _)| k != key);
    if !value.is_empty() {
        conf.push((key.to_string(), value.to_string()));
    }
    let text: String = conf.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    rot_sys::fsutil::atomic_write(&conf_path()?, text.as_bytes(), 0o644)
        .map_err(|e| format!("{e:#}"))
}

pub fn preview(locale: &str) -> Option<String> {
    let l = Locale::load(locale)?;
    Some(l.format_date(CivilDate::today(), DateStyle::Long))
}
