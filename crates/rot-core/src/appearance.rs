//! The one appearance loader: `rot.toml [appearance]` (machine layer, then
//! user layer) resolved against the palettes in Rot's data directory into
//! `rot_theme::Tokens`.
//!
//! Every component that draws (the compositor, the shell, applications,
//! `rot theme`) loads its tokens here, so a palette or setting means the same
//! thing everywhere. The built-in `rot` palette is compiled in, so a session
//! always has a theme.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_theme::{Overrides, Palette, Schemes, Tokens};
use serde::Deserialize;

use crate::config::{self, Config};

/// The compiled-in `rot` palette (also shipped as `themes/palettes/rot.toml`).
pub const BUILTIN_PALETTE: &str = include_str!("../../../themes/palettes/rot.toml");

/// Root of Rot's installed data (catalog, palettes, templates):
/// `$ROT_DATA_DIR`, default `/usr/share/rot`.
pub fn data_dir() -> PathBuf {
    std::env::var_os("ROT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/rot"))
}

/// Where palettes and Base16/24 schemes live: `<data dir>/themes`.
pub fn themes_dir() -> PathBuf {
    data_dir().join("themes")
}

/// Validates `[appearance]` with rot-theme's schema. Pass it to
/// [`config::load`], [`config::from_layers`] and
/// [`config::rot_toml_validator`].
pub fn appearance_check(t: &toml::Table) -> Vec<(String, String)> {
    match Overrides::deserialize(toml::Value::Table(t.clone())) {
        Ok(_) => vec![],
        // serde reports the offending field in the message itself.
        Err(e) => vec![("*".to_string(), e.message().to_string())],
    }
}

/// Load `rot.toml` (machine and user layers) with the appearance check.
pub fn load_config() -> Result<Config> {
    config::load(Some(&appearance_check))
}

/// Find a palette by id in `themes`: Rot's own first, then the built-in
/// `rot`, then the Base16/24 scheme collection.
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

/// [`find_palette_in`] the installed data directory.
pub fn find_palette(id: &str) -> Result<Palette> {
    find_palette_in(&themes_dir(), id)
}

/// The `[appearance]` overrides of a loaded configuration.
pub fn overrides(cfg: &Config) -> Result<Overrides> {
    Overrides::deserialize(toml::Value::Table(cfg.appearance.clone())).context("[appearance]")
}

/// Resolve the tokens of `cfg` with palettes from `themes`. `auto` follows
/// the desktop preference once the session publishes one; until then Rot is
/// dark.
pub fn tokens_in(cfg: &Config, themes: &Path) -> Result<Tokens> {
    let o = overrides(cfg)?;
    let p = find_palette_in(themes, o.palette.as_deref().unwrap_or("rot"))?;
    resolve(&p, &o)
}

/// Resolve `palette` with `overrides`: the mode rule every component shares.
pub fn resolve(palette: &Palette, overrides: &Overrides) -> Result<Tokens> {
    Ok(Tokens::resolve_auto(palette, true, overrides)?)
}

/// The user's tokens: machine layer, then user layer, then palettes from
/// the data directory. An invalid file is an error naming `file: key:
/// message`; callers keep their last good tokens (see
/// `rot_ui::watch::ThemeWatch`).
pub fn load_tokens() -> Result<Tokens> {
    tokens_in(&load_config()?, &themes_dir())
}

/// [`load_tokens`], falling back to the built-in tokens with a one-line
/// warning on stderr: a component must still start with a broken rot.toml.
pub fn load_tokens_or_builtin() -> Tokens {
    load_tokens().unwrap_or_else(|e| {
        eprintln!("rot: appearance: {e:#}; using the built-in theme");
        builtin_tokens()
    })
}

/// Built-in tokens: the compiled-in `rot` palette in dark mode.
// The palette is compiled in and covered by `builtin_palette_resolves`
// below: a failure here is a build defect, not a runtime condition.
#[allow(clippy::expect_used)]
pub fn builtin_tokens() -> Tokens {
    let p = Palette::from_toml(BUILTIN_PALETTE).expect("built-in palette parses");
    Tokens::resolve_auto(&p, true, &Overrides::default()).expect("built-in palette resolves")
}

