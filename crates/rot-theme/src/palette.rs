//! Palettes: named colour roles for a dark and a light variant.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::color::Rgba;
use crate::error::ThemeError;
use crate::scheme::Scheme;
use crate::tokens::Mode;

/// Current palette file schema.
pub const PALETTE_SCHEMA: u32 = 1;

macro_rules! roles {
    ($($field:ident => $camel:literal),* $(,)?) => {
        /// Every colour role of one palette variant. In palette files the
        /// field names are the keys; templates use the camelCase names.
        #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct Roles {
            $(pub $field: Rgba,)*
            /// The 16 terminal colours in ANSI order (0-7 normal, 8-15 bright).
            pub ansi: [Rgba; 16],
        }

        impl Roles {
            /// `(camelCase template name, colour)` for every role except `ansi`.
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variants {
    pub dark: Option<Roles>,
    pub light: Option<Roles>,
}

/// A named palette with an optional dark and light variant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    pub schema: u32,
    pub id: String,
    pub name: String,
    /// Linux console colours (VGA order); defaults to the variant's `ansi`.
    #[serde(default)]
    pub console: Option<[Rgba; 16]>,
    #[serde(default)]
    pub variants: Variants,
}

impl Palette {
    /// Parse and validate palette TOML.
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

    /// Read one palette file.
    pub fn load(path: &Path) -> Result<Palette, ThemeError> {
        let text = std::fs::read_to_string(path).map_err(|source| ThemeError::Io {
            path: path.to_owned(),
            source,
        })?;
        Palette::from_toml(&text)
    }

    /// Read every `*.toml` palette in a directory, sorted by id.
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

    /// Derive a palette from a Base16/Base24 scheme. Deterministic. The
    /// scheme's own variant (dark/light) is the only variant produced.
    ///
    /// Mapping: background=base00, surface=base01 (replaced when it is not a
    /// subtle step from the background), text=base05, muted=base04,
    /// separator=base02, unfocused=base03, accent/focused=base0D,
    /// urgent=base08, warning=base0A, success=base0B, info=base0C; selection
    /// is the monochrome inversion (text on background). ANSI follows the
    /// Base16 terminal mapping, with Base24's bright slots when present.
    ///
    /// Contrast correction (colours are moved toward black or white only as
    /// far as needed): text and muted at least 4.5:1 on background and
    /// surface; unfocused and focused at least 3:1 on background; separator
    /// at least 1.2:1; every `*_text` at least 4.5:1 on its state colour.
    pub fn from_base16(scheme: &Scheme) -> Result<Palette, ThemeError> {
        let c = |slot: &str| {
            scheme
                .color(slot)
                .ok_or_else(|| ThemeError::Invalid(format!("scheme {} lacks {slot}", scheme.id)))
        };
        let dark = scheme.mode == Mode::Dark;
        let bg = c("base00")?;
        // base01 is a subtle lift over base00 in every sane scheme; a few
        // schemes use it for something else (e.g. a saturated colour), so a
        // base01 that contrasts more than 2:1 with the background is replaced
        // by a 6% step from the background toward the opposite extreme.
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

        let both = |fg: Rgba| fg.ensure_contrast(&bg, 4.5).ensure_contrast(&surface, 4.5);
        let text = both(c("base05")?);
        let muted = both(c("base04")?);
        let accent = c("base0D")?.ensure_contrast(&bg, 3.0);
        let on = |state: Rgba| Rgba::text_on(&state, &[bg, text], 4.5);
        let (urgent, warning, success, info) =
            (c("base08")?, c("base0A")?, c("base0B")?, c("base0C")?);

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
            unfocused: c("base03")?.ensure_contrast(&bg, 3.0),
            focused: accent,
            accent,
            accent_text: on(accent),
            selection: text,
            selection_text: bg,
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
