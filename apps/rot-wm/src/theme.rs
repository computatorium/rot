//! Border and background colours from Rot's design tokens.
//!
//! Appearance comes from `rot.toml [appearance]` (palette, mode, accent),
//! resolved with `rot_theme::Tokens::resolve_auto`. Palettes are read from
//! `$ROT_DATA_DIR/themes` (default `/usr/share/rot/themes`); the built-in
//! `rot` palette is compiled in so the session always has colours.

use std::path::PathBuf;

use anyhow::{Context, Result};
use rot_theme::{Overrides, Palette, Rgba, Schemes, Tokens};
use serde::Deserialize;

const BUILTIN_PALETTE: &str = include_str!("../../../themes/palettes/rot.toml");

/// Linear-alpha RGBA in 0..=1, as the renderer wants it.
pub type Color = [f32; 4];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub background: Color,
    /// Inactive tab/stack headers.
    pub raised: Color,
    pub focused: Color,
    pub unfocused: Color,
    pub urgent: Color,
    pub bevel_light: Color,
    pub bevel_dark: Color,
    /// Header title text on `raised`/`unfocused`, and on `focused`.
    pub text: Color,
    pub text_on_focused: Color,
}

/// Colours and the UI typography (tab/stack titles).
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub colors: Colors,
    pub typography: rot_theme::Typography,
    /// Tab/stack header height, logical px: a control less one step.
    pub header_height: f64,
    /// Logical px between the header edge and its title.
    pub title_inset: f32,
}

fn c(x: Rgba) -> Color {
    [
        f32::from(x.r) / 255.0,
        f32::from(x.g) / 255.0,
        f32::from(x.b) / 255.0,
        f32::from(x.a) / 255.0,
    ]
}

impl Colors {
    pub fn from_tokens(t: &Tokens) -> Colors {
        let r = &t.colors;
        Colors {
            background: c(r.background),
            raised: c(r.raised),
            focused: c(r.focused),
            unfocused: c(r.unfocused),
            urgent: c(r.urgent),
            bevel_light: c(r.bevel_light),
            bevel_dark: c(r.bevel_dark),
            text: c(r.text),
            text_on_focused: c(r.accent_text),
        }
    }
}

impl Look {
    fn from_tokens(t: &Tokens) -> Look {
        Look {
            colors: Colors::from_tokens(t),
            typography: t.typography.clone(),
            header_height: f64::from(t.spacing.control_height.saturating_sub(t.spacing.sm)),
            title_inset: f32::from(t.spacing.sm),
        }
    }

    /// The built-in palette, dark.
    pub fn builtin() -> Look {
        // The compiled-in palette is checked by the tests below; the
        // fallback is only for a broken build.
        Palette::from_toml(BUILTIN_PALETTE)
            .ok()
            .and_then(|p| Tokens::resolve_auto(&p, true, &Overrides::default()).ok())
            .map(|t| Look::from_tokens(&t))
            .unwrap_or_else(|| Look {
                colors: Colors::fallback(),
                typography: rot_theme::Typography::default(),
                header_height: 20.0,
                title_inset: 8.0,
            })
    }
}

impl Colors {
    /// Plain grey on black: only if the built-in palette fails to load.
    fn fallback() -> Colors {
        let g = [0.5, 0.5, 0.5, 1.0];
        let w = [1.0, 1.0, 1.0, 1.0];
        let k = [0.0, 0.0, 0.0, 1.0];
        Colors {
            background: k,
            raised: g,
            focused: w,
            unfocused: g,
            urgent: [1.0, 0.0, 0.0, 1.0],
            bevel_light: w,
            bevel_dark: k,
            text: w,
            text_on_focused: k,
        }
    }
}

fn data_dir() -> PathBuf {
    std::env::var_os("ROT_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/rot"))
}

fn appearance_check(t: &toml::Table) -> Vec<(String, String)> {
    match Overrides::deserialize(toml::Value::Table(t.clone())) {
        Ok(_) => vec![],
        Err(e) => vec![("*".to_string(), e.message().to_string())],
    }
}

fn find_palette(id: &str) -> Result<Palette> {
    let themes = data_dir().join("themes");
    if let Ok(own) = Palette::load_dir(&themes.join("palettes"))
        && let Some(p) = own.into_iter().find(|p| p.id == id)
    {
        return Ok(p);
    }
    if id == "rot" {
        return Ok(Palette::from_toml(BUILTIN_PALETTE)?);
    }
    let schemes = Schemes::load(&themes.join("schemes.json"))?;
    let s = schemes
        .get(id)
        .with_context(|| format!("no palette or scheme named {id:?}"))?;
    Ok(Palette::from_base16(s)?)
}

/// Resolve the user's appearance settings. The caller keeps the previous
/// look on error.
pub fn load() -> Result<Look> {
    let cfg = rot_core::config::load(Some(&appearance_check))?;
    let o = Overrides::deserialize(toml::Value::Table(cfg.appearance)).context("[appearance]")?;
    let p = find_palette(o.palette.as_deref().unwrap_or("rot"))?;
    // `auto` follows the desktop preference once one is published; until
    // then Rot is dark (same rule as `rot theme`).
    let t = Tokens::resolve_auto(&p, true, &o)?;
    Ok(Look::from_tokens(&t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_palette_gives_opaque_distinct_border_colours() {
        let p = Palette::from_toml(BUILTIN_PALETTE).unwrap();
        Tokens::resolve_auto(&p, true, &Overrides::default()).unwrap();
        let c = Look::builtin().colors;
        assert_eq!(c.background[3], 1.0);
        assert_ne!(c.focused, c.unfocused);
        assert_ne!(c.bevel_light, c.bevel_dark);
        // Focus is the accent (muted cherry blossom #d8a0b4 in `rot` dark).
        assert_eq!(
            c.focused,
            [
                0xd8 as f32 / 255.0,
                0xa0 as f32 / 255.0,
                0xb4 as f32 / 255.0,
                1.0
            ]
        );
        // Clearly different from unfocused: at least 0.2 apart in some channel.
        let d = c
            .focused
            .iter()
            .zip(c.unfocused)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(d > 0.2, "focused and unfocused too similar: {d}");
    }

    #[test]
    fn appearance_accent_override_reaches_the_focused_border() {
        let p = Palette::from_toml(BUILTIN_PALETTE).unwrap();
        let o: Overrides = toml::from_str("accent = \"#3366cc\"").unwrap();
        let t = Tokens::resolve_auto(&p, true, &o).unwrap();
        let c = Colors::from_tokens(&t);
        assert_eq!(
            c.focused,
            [
                0x33 as f32 / 255.0,
                0x66 as f32 / 255.0,
                0xcc as f32 / 255.0,
                1.0
            ]
        );
    }
}
