//! Border and background colours from Rot's design tokens.
//!
//! Appearance comes from `rot_core::appearance`, the one loader shared by
//! every Rot component; this module only converts the tokens to the
//! renderer's colour format.

use anyhow::Result;
use rot_core::appearance;
use rot_theme::{Rgba, Tokens};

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
        Look::from_tokens(&appearance::builtin_tokens())
    }
}

/// Resolve the user's appearance settings. The caller keeps the previous
/// look on error.
pub fn load() -> Result<Look> {
    Ok(Look::from_tokens(&appearance::load_tokens()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_palette_gives_opaque_distinct_border_colours() {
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
        let p = rot_theme::Palette::from_toml(appearance::BUILTIN_PALETTE).unwrap();
        let o: rot_theme::Overrides = toml::from_str("accent = \"#3366cc\"").unwrap();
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
