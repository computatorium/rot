use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::color::Rgba;
use crate::error::ThemeError;
use crate::palette::{Palette, Roles};
use crate::space::Oklch;

pub(crate) fn whole(v: f32) -> f32 {
    rot_base::round_step(f64::from(v), 1.0) as f32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Dark,
    Light,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::Light => "light",
        }
    }

    pub fn opposite(self) -> Mode {
        match self {
            Mode::Dark => Mode::Light,
            Mode::Light => Mode::Dark,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModeSetting {
    Dark,
    Light,
    #[default]
    Auto,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Comfortable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spacing {
    pub unit: u16,
    pub xs: u16,
    pub sm: u16,
    pub md: u16,
    pub lg: u16,
    pub xl: u16,
    pub xxl: u16,

    pub control_height: u16,

    pub radius: u16,
}

impl Spacing {
    pub fn note(&self) -> u16 {
        60 * self.unit
    }
}

impl Density {
    pub fn spacing(self) -> Spacing {
        let (unit, control_height) = match self {
            Density::Compact => (3, 24),
            Density::Normal => (4, 28),
            Density::Comfortable => (5, 34),
        };
        Spacing {
            unit,
            xs: unit,
            sm: unit * 2,
            md: unit * 3,
            lg: unit * 4,
            xl: unit * 6,
            xxl: unit * 8,
            control_height,
            radius: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Easing {
    Linear,
    #[default]
    EaseOut,
    EaseInOut,
}

impl Easing {
    pub fn apply(self, t: f32) -> f32 {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self {
            Easing::Linear => t,
            Easing::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Easing::EaseInOut if t < 0.5 => 2.0 * t * t,
            Easing::EaseInOut => 1.0 - 2.0 * (1.0 - t) * (1.0 - t),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    pub enabled: bool,

    pub duration_ms: u16,
    pub easing: Easing,

    pub sweep_ms: u16,

    pub spring_ms: u16,
}

impl Default for Motion {
    fn default() -> Self {
        Motion {
            enabled: true,
            duration_ms: 90,
            easing: Easing::EaseOut,
            sweep_ms: 1600,
            spring_ms: 700,
        }
    }
}

impl Motion {
    pub fn effective_duration_ms(&self) -> u16 {
        if self.enabled { self.duration_ms } else { 0 }
    }

    pub fn animates(&self) -> bool {
        self.effective_duration_ms() > 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    pub ui_family: String,
    pub ui_size_px: f32,
    pub mono_family: String,
    pub document_family: String,
    pub mono_size_px: f32,
    pub ligatures: bool,
}

impl Default for Typography {
    fn default() -> Self {
        Typography {
            ui_family: "Inter".into(),
            ui_size_px: 14.0,
            mono_family: "IBM Plex Mono".into(),
            document_family: "Inter".into(),
            mono_size_px: 13.0,
            ligatures: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextRole {
    Caption,

    #[default]
    Body,

    Strong,

    Title,

    Heading,

    Mono,
}

pub const TEXT_CONTRAST: f64 = 4.5;

pub(crate) const INDICATOR_CONTRAST: f64 = 3.0;

const QUIET_MIX: f64 = 0.16;

const SOFT_MIX: f64 = 0.32;

const PAPER_LIGHT: (f64, f64) = (0.93, 0.075);

const PAPER_DARK: (f64, f64) = (0.36, 0.06);

const PAPER_STRIP_MIX: f64 = 0.08;

const PAPER_MUTED_MIX: f64 = 0.35;

const GLASS_ALPHA: u8 = 217;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Paper {
    #[default]
    Yellow,
    Blue,
    Green,
    Pink,
    Purple,
    Grey,
}

impl Paper {
    pub const ALL: [Paper; 6] = [
        Paper::Yellow,
        Paper::Blue,
        Paper::Green,
        Paper::Pink,
        Paper::Purple,
        Paper::Grey,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Paper::Yellow => "yellow",
            Paper::Blue => "blue",
            Paper::Green => "green",
            Paper::Pink => "pink",
            Paper::Purple => "purple",
            Paper::Grey => "grey",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Paper::Yellow => "Yellow",
            Paper::Blue => "Blue",
            Paper::Green => "Green",
            Paper::Pink => "Pink",
            Paper::Purple => "Purple",
            Paper::Grey => "Grey",
        }
    }

    fn hue(self) -> Option<f64> {
        match self {
            Paper::Yellow => Some(100.0),
            Paper::Blue => Some(235.0),
            Paper::Green => Some(150.0),
            Paper::Pink => Some(355.0),
            Paper::Purple => Some(305.0),
            Paper::Grey => None,
        }
    }
}

impl FromStr for Paper {
    type Err = ThemeError;

    fn from_str(s: &str) -> Result<Paper, ThemeError> {
        Paper::ALL
            .into_iter()
            .find(|p| p.as_str() == s)
            .ok_or_else(|| ThemeError::Invalid(format!("unknown paper colour {s:?}")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaperInk {
    pub paper: Rgba,
    pub strip: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub glass: Rgba,
    pub selection: Rgba,
    pub selection_quiet: Rgba,
}

pub const WEIGHT_REGULAR: f32 = 400.0;

pub const WEIGHT_STRONG: f32 = 600.0;

impl Typography {
    pub fn size(&self, role: TextRole) -> f32 {
        let b = self.ui_size_px;
        match role {
            TextRole::Caption => whole(b * 6.0 / 7.0).max(6.0),
            TextRole::Body | TextRole::Strong => b,
            TextRole::Title => whole(b * 8.0 / 7.0),
            TextRole::Heading => whole(b * 10.0 / 7.0),
            TextRole::Mono => self.mono_size_px,
        }
    }

    pub fn weight(role: TextRole) -> f32 {
        match role {
            TextRole::Strong | TextRole::Title | TextRole::Heading => WEIGHT_STRONG,
            TextRole::Caption | TextRole::Body | TextRole::Mono => WEIGHT_REGULAR,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AccentSetting {
    #[default]
    Palette,
    Color(Rgba),
}

impl FromStr for AccentSetting {
    type Err = ThemeError;
    fn from_str(s: &str) -> Result<Self, ThemeError> {
        if s == "palette" {
            Ok(AccentSetting::Palette)
        } else {
            Ok(AccentSetting::Color(Rgba::parse(s)?))
        }
    }
}

impl Serialize for AccentSetting {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            AccentSetting::Palette => s.serialize_str("palette"),
            AccentSetting::Color(c) => s.serialize_str(&c.hex()),
        }
    }
}

impl<'de> Deserialize<'de> for AccentSetting {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamedAccent {
    pub name: &'static str,
    pub color: Rgba,
}

pub(crate) const ACCENTS: [NamedAccent; 9] = [
    NamedAccent {
        name: "blue",
        color: Rgba::rgb(0x35, 0x84, 0xe4),
    },
    NamedAccent {
        name: "teal",
        color: Rgba::rgb(0x21, 0x90, 0xa4),
    },
    NamedAccent {
        name: "green",
        color: Rgba::rgb(0x3a, 0x94, 0x4a),
    },
    NamedAccent {
        name: "yellow",
        color: Rgba::rgb(0xc8, 0x88, 0x00),
    },
    NamedAccent {
        name: "orange",
        color: Rgba::rgb(0xed, 0x5b, 0x00),
    },
    NamedAccent {
        name: "red",
        color: Rgba::rgb(0xe6, 0x2d, 0x42),
    },
    NamedAccent {
        name: "pink",
        color: Rgba::rgb(0xd5, 0x61, 0x99),
    },
    NamedAccent {
        name: "purple",
        color: Rgba::rgb(0x91, 0x41, 0xac),
    },
    NamedAccent {
        name: "slate",
        color: Rgba::rgb(0x6f, 0x83, 0x96),
    },
];

impl NamedAccent {
    pub fn nearest_name(c: Rgba) -> &'static str {
        let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).pow(2);
        let distance = |a: &NamedAccent| d(c.r, a.color.r) + d(c.g, a.color.g) + d(c.b, a.color.b);
        ACCENTS
            .iter()
            .min_by_key(|a| distance(a))
            .map_or("blue", |a| a.name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    pub palette: Option<String>,
    pub mode: Option<ModeSetting>,
    pub accent: Option<AccentSetting>,

    pub font: Option<String>,
    pub mono_font: Option<String>,
    pub document_font: Option<String>,

    pub size: Option<f32>,
    pub density: Option<Density>,

    pub motion: Option<bool>,

    pub motion_ms: Option<u16>,

    pub easing: Option<Easing>,

    pub sweep_ms: Option<u16>,
    pub spring_ms: Option<u16>,
    pub ligatures: Option<bool>,

    #[serde(default, deserialize_with = "icon_theme_name")]
    pub icon_theme: Option<String>,
}

fn icon_theme_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let s = String::deserialize(d)?;
    if s.is_empty() || s == "." || s == ".." || s.contains(['/', '\0']) {
        return Err(serde::de::Error::custom(format!(
            "icon_theme {s:?} must be an icon theme name such as \"Adwaita\", not a path"
        )));
    }
    Ok(Some(s))
}

impl Overrides {
    pub fn mode_for(&self, prefers_dark: bool) -> Mode {
        match self.mode.unwrap_or_default() {
            ModeSetting::Dark => Mode::Dark,
            ModeSetting::Light => Mode::Light,
            ModeSetting::Auto if prefers_dark => Mode::Dark,
            ModeSetting::Auto => Mode::Light,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub palette_id: String,
    pub palette_name: String,
    pub mode: Mode,
    pub colors: Roles,

    pub accent_fg: Rgba,

    pub selection_quiet: Rgba,

    pub selection_soft: Rgba,

    pub glass_alpha: u8,

    pub console: [Rgba; 16],
    pub typography: Typography,
    pub density: Density,
    pub spacing: Spacing,
    pub motion: Motion,
}

impl Tokens {
    pub fn resolve(
        palette: &Palette,
        mode: Mode,
        overrides: &Overrides,
    ) -> Result<Tokens, ThemeError> {
        let mut colors = palette
            .variant(mode)
            .ok_or_else(|| ThemeError::MissingVariant {
                palette: palette.id.clone(),
                mode,
            })?
            .clone();

        if let Some(AccentSetting::Color(c)) = overrides.accent {
            let ring = c
                .ensure_contrast(&colors.background, INDICATOR_CONTRAST)
                .ensure_contrast(&colors.surface, INDICATOR_CONTRAST);
            colors.accent = ring;
            colors.focused = ring;
            colors.accent_text =
                Rgba::text_on(&ring, &[colors.background, colors.text], TEXT_CONTRAST);
        }
        colors.selection = colors.accent;
        colors.selection_text = colors.accent_text;
        let selection_quiet = colors.surface.mix(&colors.text, QUIET_MIX);
        let selection_soft = colors.sunken.mix(&colors.selection, SOFT_MIX);
        let accent_fg = colors
            .accent
            .ensure_contrast(&colors.background, TEXT_CONTRAST);

        let mut typography = Typography::default();
        if let Some(f) = &overrides.font {
            if f.trim().is_empty() {
                return Err(ThemeError::Invalid("appearance.font is empty".into()));
            }
            typography.ui_family = f.clone();
        }
        if let Some(f) = &overrides.mono_font {
            if f.trim().is_empty() {
                return Err(ThemeError::Invalid("appearance.mono_font is empty".into()));
            }
            typography.mono_family = f.clone();
        }
        if let Some(f) = &overrides.document_font {
            if f.trim().is_empty() {
                return Err(ThemeError::Invalid(
                    "appearance.document_font is empty".into(),
                ));
            }
            typography.document_family = f.clone();
        }
        if let Some(size) = overrides.size {
            if !(6.0..=72.0).contains(&size) {
                return Err(ThemeError::Invalid(format!(
                    "appearance.size {size} is outside 6..=72"
                )));
            }
            let default = Typography::default();
            typography.ui_size_px = size;
            typography.mono_size_px = whole(size * default.mono_size_px / default.ui_size_px);
        }
        if let Some(l) = overrides.ligatures {
            typography.ligatures = l;
        }

        let density = overrides.density.unwrap_or_default();
        let mut motion = Motion::default();
        if let Some(on) = overrides.motion {
            motion.enabled = on;
        }
        if let Some(ms) = overrides.motion_ms {
            if !(1..=500).contains(&ms) {
                return Err(ThemeError::Invalid(format!(
                    "appearance.motion_ms {ms} is outside 1..=500 (use motion = false to switch animation off)"
                )));
            }
            motion.duration_ms = ms;
        }
        if let Some(e) = overrides.easing {
            motion.easing = e;
        }
        if let Some(ms) = overrides.sweep_ms {
            if !(200..=10_000).contains(&ms) {
                return Err(ThemeError::Invalid(format!(
                    "appearance.sweep_ms {ms} is outside 200..=10000"
                )));
            }
            motion.sweep_ms = ms;
        }
        if let Some(ms) = overrides.spring_ms {
            if !(100..=5000).contains(&ms) {
                return Err(ThemeError::Invalid(format!(
                    "appearance.spring_ms {ms} is outside 100..=5000"
                )));
            }
            motion.spring_ms = ms;
        }

        Ok(Tokens {
            palette_id: palette.id.clone(),
            palette_name: palette.name.clone(),
            mode,
            console: palette.console.unwrap_or(colors.ansi),
            colors,
            accent_fg,
            selection_quiet,
            selection_soft,
            glass_alpha: GLASS_ALPHA,
            typography,
            density,
            spacing: density.spacing(),
            motion,
        })
    }

    pub fn paper(&self, paper: Paper) -> PaperInk {
        let (l, c) = match self.mode {
            Mode::Light => PAPER_LIGHT,
            Mode::Dark => PAPER_DARK,
        };
        let (h, c) = match paper.hue() {
            Some(h) => (h, c),
            None => (0.0, 0.0),
        };
        let fill = Rgba::from_oklch(Oklch { l, c, h });
        let strip = fill.mix(&self.colors.text, PAPER_STRIP_MIX);
        let text = Rgba::text_on(
            &fill,
            &[self.colors.text, self.colors.background],
            TEXT_CONTRAST,
        );
        let selection = fill.mix(&self.colors.selection, SOFT_MIX);
        let selection_quiet = fill.mix(&self.colors.text, QUIET_MIX);
        let text = text
            .ensure_contrast(&strip, TEXT_CONTRAST)
            .ensure_contrast(&selection, TEXT_CONTRAST)
            .ensure_contrast(&selection_quiet, TEXT_CONTRAST);
        let muted = text
            .mix(&fill, PAPER_MUTED_MIX)
            .ensure_contrast(&fill, TEXT_CONTRAST)
            .ensure_contrast(&strip, TEXT_CONTRAST);
        PaperInk {
            paper: fill,
            glass: fill.with_alpha(self.glass_alpha),
            strip,
            text,
            muted,
            selection,
            selection_quiet,
        }
    }

    pub fn resolve_auto(
        palette: &Palette,
        prefers_dark: bool,
        overrides: &Overrides,
    ) -> Result<Tokens, ThemeError> {
        let want = overrides.mode_for(prefers_dark);
        let mode = if palette.variant(want).is_none() && palette.variant(want.opposite()).is_some()
        {
            want.opposite()
        } else {
            want
        };
        Tokens::resolve(palette, mode, overrides)
    }
}
