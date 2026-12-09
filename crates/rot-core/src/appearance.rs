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

#[allow(clippy::expect_used)]
pub fn builtin_tokens() -> Tokens {
    let p = Palette::from_toml(BUILTIN_PALETTE).expect("built-in palette parses");
    Tokens::resolve_auto(&p, true, &Overrides::default()).expect("built-in palette resolves")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn themes() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes")
    }

    fn tokens(layers: &[(&str, &str)]) -> Result<Tokens> {
        let layers: Vec<_> = layers
            .iter()
            .map(|(f, t)| (Some(Path::new(*f)), *t))
            .collect();
        let cfg = config::from_layers(&layers, Some(&appearance_check))?;
        tokens_in(&cfg, &themes())
    }

    #[test]
    fn builtin_palette_resolves() {
        let t = builtin_tokens();
        assert_eq!(t.palette_id, "rot");
        assert_eq!(t.colors.accent.hex(), "#d8a0b4");
    }

    #[test]
    fn empty_layers_give_the_builtin_tokens() {
        assert_eq!(tokens(&[]).ok(), Some(builtin_tokens()));
    }

    #[test]
    fn user_layer_overrides_system_layer() {
        let system = "[appearance]\npalette = \"rot-contrast\"\naccent = \"#3366cc\"\n";
        let user = "[appearance]\naccent = \"#cc6633\"\n";
        let sys = tokens(&[("/etc/rot/rot.toml", system)]).ok();
        let both = tokens(&[("/etc/rot/rot.toml", system), ("user/rot.toml", user)]).ok();
        let (Some(sys), Some(both)) = (sys, both) else {
            panic!("both layers are valid");
        };
        assert_eq!(sys.palette_id, "rot-contrast");
        assert_eq!(sys.colors.accent.hex(), "#3366cc");

        assert_eq!(both.palette_id, "rot-contrast");
        assert_eq!(both.colors.accent.hex(), "#cc6633");
    }

    #[test]
    fn broken_user_file_is_an_error_so_callers_keep_the_last_good() {
        let system = "[appearance]\naccent = \"#3366cc\"\n";
        let good = tokens(&[("/etc/rot/rot.toml", system)]).ok();
        let broken = "[appearance]\ndensity = \"huge\"\n";
        let Err(e) = tokens(&[("/etc/rot/rot.toml", system), ("user/rot.toml", broken)]) else {
            panic!("a broken file must not resolve");
        };
        assert!(format!("{e:#}").contains("appearance"), "{e:#}");

        assert_eq!(
            good.map(|t| t.colors.accent.hex()),
            Some("#3366cc".to_string())
        );
        assert!(tokens(&[("user/rot.toml", "[appearance\n")]).is_err());
    }

    #[test]
    fn unknown_palette_is_an_error() {
        assert!(tokens(&[("rot.toml", "[appearance]\npalette = \"nope\"\n")]).is_err());
    }
}
