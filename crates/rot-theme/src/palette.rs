use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::color::Rgba;
use crate::error::ThemeError;
use crate::scheme::Scheme;
use crate::tokens::{INDICATOR_CONTRAST, Mode, TEXT_CONTRAST};

pub const PALETTE_SCHEMA: u32 = 1;

macro_rules! roles {
    ($($field:ident => $camel:literal),* $(,)?) => {

        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct Roles {
            $(pub $field: Rgba,)*

            pub ansi: [Rgba; 16],
        }

        impl Roles {

            pub fn named(&self) -> Vec<(&'static str, Rgba)> {
                vec![$(($camel, self.$field)),*]
            }
        }
    };
}

roles! {
    background => "background",
    surface => "surface",
    raised => "raised",
    sunken => "sunken",
    text => "text",
    muted => "muted",
    separator => "separator",
    unfocused => "unfocused",
    focused => "focused",
    accent => "accent",
    accent_text => "accentText",
    selection => "selection",
    selection_text => "selectionText",
    urgent => "urgent",
    urgent_text => "urgentText",
    warning => "warning",
    warning_text => "warningText",
    success => "success",
    success_text => "successText",
    info => "info",
    info_text => "infoText",
    bevel_light => "bevelLight",
    bevel_dark => "bevelDark",
}

impl Roles {
    pub fn setting(&self, id: &str) -> Option<Rgba> {
        match id {
            "theme" => Some(self.background),
            "palette" => Some(self.accent),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variants {
    pub dark: Option<Roles>,
    pub light: Option<Roles>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    pub schema: u32,
    pub id: String,
    pub name: String,

    #[serde(default)]
    pub console: Option<[Rgba; 16]>,
    #[serde(default)]
    pub variants: Variants,
}

impl Palette {
    pub fn from_toml(text: &str) -> Result<Palette, ThemeError> {
        let p: Palette = toml::from_str(text)?;
        if p.schema != PALETTE_SCHEMA {
            return Err(ThemeError::Invalid(format!(
                "palette {:?}: unsupported schema {} (expected {PALETTE_SCHEMA})",
                p.id, p.schema
            )));
        }
        let id_ok = !p.id.is_empty()
            && p.id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
        if !id_ok {
            return Err(ThemeError::Invalid(format!(
                "invalid palette id {:?}",
                p.id
            )));
        }
        if p.variants.dark.is_none() && p.variants.light.is_none() {
            return Err(ThemeError::Invalid(format!(
                "palette {:?} defines no variant",
                p.id
            )));
        }
        Ok(p)
    }

    pub fn to_toml(&self) -> Result<String, ThemeError> {
        toml::to_string_pretty(self).map_err(|e| ThemeError::Invalid(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Palette, ThemeError> {
        let text = crate::error::read_text(path)?;
        Palette::from_toml(&text)
    }

    pub fn load_dir(dir: &Path) -> Result<Vec<Palette>, ThemeError> {
        let io = |source| ThemeError::Io {
            path: dir.to_owned(),
            source,
        };
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).map_err(io)? {
            let path = entry.map_err(io)?.path();
            if path.extension().is_some_and(|e| e == "toml") {
                out.push(Palette::load(&path)?);
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(out)
    }

    pub fn variant(&self, mode: Mode) -> Option<&Roles> {
        match mode {
            Mode::Dark => self.variants.dark.as_ref(),
            Mode::Light => self.variants.light.as_ref(),
        }
    }

    pub fn from_base16(scheme: &Scheme) -> Result<Palette, ThemeError> {
        let c = |slot: &str| {
            scheme
                .color(slot)
                .ok_or_else(|| ThemeError::Invalid(format!("scheme {} lacks {slot}", scheme.id)))
        };
        let dark = scheme.mode == Mode::Dark;
        let bg = c("base00")?;

        let surface = {
            let s = c("base01")?;
            if s.contrast(&bg) <= 2.0 {
                s
            } else {
                bg.mix(&bg.extreme_against(), 0.06)
            }
        };
        let black = Rgba::BLACK;
        let white = Rgba::WHITE;

        let at = |fg: Rgba, min: f64| fg.ensure_contrast(&bg, min).ensure_contrast(&surface, min);
        let both = |fg: Rgba| at(fg, TEXT_CONTRAST);
        let text = both(c("base05")?);
        let muted = both(c("base04")?);
        let accent = at(c("base0D")?, INDICATOR_CONTRAST);
        let on = |state: Rgba| Rgba::text_on(&state, &[bg, text], TEXT_CONTRAST);
        let (urgent, warning, success, info) = (
            both(c("base08")?),
            both(c("base0A")?),
            both(c("base0B")?),
            both(c("base0C")?),
        );

        let bright = |normal: &str, bright: &str| -> Result<Rgba, ThemeError> {
            if scheme.has_base24() {
                c(bright)
            } else {
                c(normal)
            }
        };
        let ansi = [
            bg,
            c("base08")?,
            c("base0B")?,
            c("base0A")?,
            c("base0D")?,
            c("base0E")?,
            c("base0C")?,
            c("base05")?,
            c("base03")?,
            bright("base08", "base12")?,
            bright("base0B", "base14")?,
            bright("base0A", "base13")?,
            bright("base0D", "base16")?,
            bright("base0E", "base17")?,
            bright("base0C", "base15")?,
            c("base07")?,
        ];

        let roles = Roles {
            background: bg,
            surface,
            raised: if dark {
                surface.mix(&white, 0.06)
            } else {
                surface.mix(&white, 0.6)
            },
            sunken: if dark {
                bg.mix(&black, 0.4)
            } else {
                bg.mix(&black, 0.05)
            },
            text,
            muted,
            separator: c("base02")?.ensure_contrast(&bg, 1.2),
            unfocused: at(c("base03")?, INDICATOR_CONTRAST),
            focused: accent,
            accent,
            accent_text: on(accent),
            selection: accent,
            selection_text: on(accent),
            urgent,
            urgent_text: on(urgent),
            warning,
            warning_text: on(warning),
            success,
            success_text: on(success),
            info,
            info_text: on(info),
            bevel_light: if dark {
                surface.mix(&white, 0.14)
            } else {
                white
            },
            bevel_dark: if dark {
                bg.mix(&black, 0.5)
            } else {
                surface.mix(&black, 0.18)
            },
            ansi,
        };
        let variants = if dark {
            Variants {
                dark: Some(roles),
                light: None,
            }
        } else {
            Variants {
                dark: None,
                light: Some(roles),
            }
        };
        Ok(Palette {
            schema: PALETTE_SCHEMA,
            id: scheme.id.clone(),
            name: scheme.name.clone(),
            console: None,
            variants,
        })
    }
}
