use anyhow::Result;
use rot_core::appearance;
use rot_theme::{Rgba, Tokens};

pub type Color = [f32; 4];

pub const BLANK: Color = [0.0, 0.0, 0.0, 1.0];
pub const CLEAR: Color = [0.0, 0.0, 0.0, 0.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub background: Color,

    pub raised: Color,
    pub focused: Color,
    pub unfocused: Color,
    pub urgent: Color,
    pub bevel_light: Color,
    pub bevel_dark: Color,

    pub text: Color,
    pub text_on_focused: Color,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub colors: Colors,
    pub typography: rot_theme::Typography,

    pub header_height: f64,

    pub title_inset: f32,

    pub note: f64,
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
            note: f64::from(t.spacing.note()),
        }
    }

    pub fn builtin() -> Look {
        Look::from_tokens(&appearance::builtin_tokens())
    }
}

pub fn load() -> Result<Look> {
    Ok(Look::from_tokens(&appearance::load_tokens()?))
}
