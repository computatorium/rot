use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_theme::{Overrides, Palette, Schemes, Tokens};
use serde::Deserialize;

use crate::config::{self, Config};

pub const BUILTIN_PALETTE: &str = include_str!("../../../themes/palettes/rot.toml");

pub fn data_dir() -> PathBuf {
    std::env::var_os("ROT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/rot"))
}

pub fn themes_dir() -> PathBuf {
    data_dir().join("themes")
}

pub fn appearance_check(t: &toml::Table) -> Vec<(String, String)> {
    match Overrides::deserialize(toml::Value::Table(t.clone())) {
        Ok(_) => vec![],

        Err(e) => vec![("*".to_string(), e.message().to_string())],
    }
}

pub fn load_config() -> Result<Config> {
    config::load(Some(&appearance_check))
}

pub fn find_palette_in(themes: &Path, id: &str) -> Result<Palette> {
    if let Ok(own) = Palette::load_dir(&themes.join("palettes"))
        && let Some(p) = own.into_iter().find(|p| p.id == id)
    {
        return Ok(p);
    }
    if id == "rot" {
        return Ok(Palette::from_toml(BUILTIN_PALETTE)?);
    }
    let schemes = Schemes::load(&themes.join("schemes.json"))?;
    let s = schemes.get(id).with_context(|| {
        format!("no palette or scheme named {id:?} (see `rot theme list --all`)")
    })?;
    Ok(Palette::from_base16(s)?)
}

pub fn find_palette(id: &str) -> Result<Palette> {
    find_palette_in(&themes_dir(), id)
}

pub fn overrides(cfg: &Config) -> Result<Overrides> {
    Overrides::deserialize(toml::Value::Table(cfg.appearance.clone())).context("[appearance]")
}

pub fn tokens_in(cfg: &Config, themes: &Path) -> Result<Tokens> {
    let o = overrides(cfg)?;
    let p = find_palette_in(themes, o.palette.as_deref().unwrap_or("rot"))?;
    resolve(&p, &o)
}

pub fn resolve(palette: &Palette, overrides: &Overrides) -> Result<Tokens> {
    Ok(Tokens::resolve_auto(palette, true, overrides)?)
}

pub fn load_tokens() -> Result<Tokens> {
    tokens_in(&load_config()?, &themes_dir())
}

pub fn load_tokens_or_builtin() -> Tokens {
    load_tokens().unwrap_or_else(|e| {
        eprintln!("rot: appearance: {e:#}; using the built-in theme");
        builtin_tokens()
    })
}

fn try_builtin_tokens() -> Result<Tokens> {
    let p = Palette::from_toml(BUILTIN_PALETTE).context("built-in palette")?;
    Ok(Tokens::resolve_auto(&p, true, &Overrides::default())?)
}

pub fn builtin_tokens() -> Tokens {
    try_builtin_tokens().unwrap_or_else(|e| {
        eprintln!("rot: appearance: the built-in theme is unusable: {e:#}");
        std::process::exit(1)
    })
}
