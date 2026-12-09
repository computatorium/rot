//! Resolved design tokens.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::color::Rgba;
use crate::error::ThemeError;
use crate::palette::{Palette, Roles};

/// `v` rounded to a whole number of logical pixels.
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

/// `[appearance] mode`: `dark`, `light` or `auto`.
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

/// Spacing scale in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spacing {
    /// Base unit; every step below is a multiple.
    pub unit: u16,
    pub xs: u16,
    pub sm: u16,
    pub md: u16,
    pub lg: u16,
    pub xl: u16,
    pub xxl: u16,
    /// Height of a standard control (button, entry, list row).
    pub control_height: u16,
    /// Corner radius: 0. Rot's look is rectangular (docs/DESIGN.md
    /// "Shape"); kept as a token so outward templates render `@radius@`.
    pub radius: u16,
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
    /// The eased fraction for a linear one: `t` is clamped to 0..=1 (a
    /// non-finite `t` is 0), and 0 and 1 map to themselves.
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
    /// The ceiling for any transition (`appearance.motion_ms`).
    pub duration_ms: u16,
    pub easing: Easing,
    /// One sweep of an indeterminate progress bar (`appearance.sweep_ms`).
    pub sweep_ms: u16,
}

impl Default for Motion {
    fn default() -> Self {
        Motion {
            enabled: true,
            duration_ms: 90,
            easing: Easing::EaseOut,
            sweep_ms: 1600,
        }
    }
}

impl Motion {
    /// Duration to animate with: 0 when motion is disabled.
    pub fn effective_duration_ms(&self) -> u16 {
        if self.enabled { self.duration_ms } else { 0 }
    }

    /// Whether anything may animate: false when motion is disabled, and
    /// then animations jump to their end and ask for no frames.
    pub fn animates(&self) -> bool {
        self.effective_duration_ms() > 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    pub ui_family: String,
    pub ui_size_px: f32,
    pub mono_family: String,
    pub mono_size_px: f32,
    pub ligatures: bool,
}

impl Default for Typography {
    fn default() -> Self {
        Typography {
            ui_family: "Inter".into(),
            ui_size_px: 14.0,
            mono_family: "IBM Plex Mono".into(),
            mono_size_px: 13.0,
            ligatures: false,
        }
    }
}

/// A step of the type scale (docs/DESIGN.md "Type"). Sizes derive from
/// [`Typography::ui_size_px`] (and `mono_size_px`), so `appearance.size`
/// scales the whole scale; callers never write a font size or weight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextRole {
    /// Secondary detail: status-bar fields, hints under controls, counts.
    Caption,
    /// Everything else: labels, controls, rows, paragraphs.
    #[default]
    Body,
    /// Body size, semibold: emphasis inside rows, cards and dialogs.
    Strong,
    /// Section titles inside a page, card titles.
    Title,
    /// Page titles and empty-state headlines; at most one per view.
    Heading,
    /// Paths, commands, logs, values a user may copy.
    Mono,
}

/// The regular weight.
pub const WEIGHT_REGULAR: f32 = 400.0;
/// The emphasis weight; Rot uses no other weights.
pub const WEIGHT_STRONG: f32 = 600.0;

impl Typography {
    /// Font size of `role` in logical px (whole px; base 14 gives
    /// 12 / 14 / 14 / 16 / 20, mono 13).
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

    /// Font weight of `role`.
    pub fn weight(role: TextRole) -> f32 {
        match role {
            TextRole::Strong | TextRole::Title | TextRole::Heading => WEIGHT_STRONG,
            TextRole::Caption | TextRole::Body | TextRole::Mono => WEIGHT_REGULAR,
        }
    }
}

/// `[appearance] accent`: `"palette"` or `"#rrggbb"`.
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

/// The `[appearance]` table of `rot.toml`. Every field is optional; an
/// unset field leaves the palette's (or default) value alone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overrides {
    /// Palette id; consumed by whoever picks the [`Palette`] to resolve.
    pub palette: Option<String>,
    pub mode: Option<ModeSetting>,
    pub accent: Option<AccentSetting>,
    /// UI font family.
    pub font: Option<String>,
    pub mono_font: Option<String>,
    /// UI font size in logical pixels; the mono size scales with it.
    pub size: Option<f32>,
    pub density: Option<Density>,
    /// `false` disables animation.
    pub motion: Option<bool>,
    /// Ceiling for any transition, in milliseconds (1..=500, default 90).
    pub motion_ms: Option<u16>,
    /// Easing curve of transitions: `linear`, `ease-out`, `ease-in-out`.
    pub easing: Option<Easing>,
    /// One sweep of an indeterminate progress bar, in milliseconds
    /// (200..=10000, default 1600).
    pub sweep_ms: Option<u16>,
    pub ligatures: Option<bool>,
    /// freedesktop icon theme name (`Adwaita`, `Papirus`): a plain
    /// directory name under an icons directory, never a path.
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
    /// The mode to resolve: explicit setting, or `prefers_dark` for `auto`
    /// and for no setting.
    pub fn mode_for(&self, prefers_dark: bool) -> Mode {
        match self.mode.unwrap_or_default() {
            ModeSetting::Dark => Mode::Dark,
            ModeSetting::Light => Mode::Light,
            ModeSetting::Auto if prefers_dark => Mode::Dark,
            ModeSetting::Auto => Mode::Light,
        }
    }
}

/// Everything a consumer reads: resolved colours, typography, density and
/// motion for one palette in one mode.
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    pub palette_id: String,
    pub palette_name: String,
    pub mode: Mode,
    pub colors: Roles,
    /// The accent made legible as text on `background` (at least 4.5:1).
    pub accent_fg: Rgba,
    /// Linux console colours (palette `console`, else the ANSI colours).
    pub console: [Rgba; 16],
    pub typography: Typography,
    pub density: Density,
    pub spacing: Spacing,
    pub motion: Motion,
}

impl Tokens {
    /// Resolve `palette` in `mode`, applying `overrides`. Override
    /// precedence: an explicit override beats the palette, which beats the
    /// built-in defaults. An explicit accent colour is used as given (also
    /// as `focused`); only `accent_text` and `accent_fg` are derived.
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
            colors.accent = c;
            colors.focused = c;
            colors.accent_text = Rgba::text_on(&c, &[colors.background, colors.text], 4.5);
        }
        let accent_fg = colors.accent.ensure_contrast(&colors.background, 4.5);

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

        Ok(Tokens {
            palette_id: palette.id.clone(),
            palette_name: palette.name.clone(),
            mode,
            console: palette.console.unwrap_or(colors.ansi),
            colors,
            accent_fg,
            typography,
            density,
            spacing: density.spacing(),
            motion,
        })
    }

    /// Resolve with the mode taken from `overrides.mode` (`auto` follows
    /// `prefers_dark`). If the palette lacks that variant, the other one is
    /// used (imported schemes carry only their own variant).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_scale_follows_the_base_size() {
        let t = Typography::default();
        let sizes = [
            TextRole::Caption,
            TextRole::Body,
            TextRole::Strong,
            TextRole::Title,
            TextRole::Heading,
            TextRole::Mono,
        ]
        .map(|r| t.size(r));
        assert_eq!(sizes, [12.0, 14.0, 14.0, 16.0, 20.0, 13.0]);
        let big = Typography {
            ui_size_px: 16.0,
            ..Typography::default()
        };
        assert_eq!(big.size(TextRole::Heading), 23.0);
        assert_eq!(Typography::weight(TextRole::Title), WEIGHT_STRONG);
        assert_eq!(Typography::weight(TextRole::Caption), WEIGHT_REGULAR);
    }

    #[test]
    fn rectangular_at_every_density() {
        for d in [Density::Compact, Density::Normal, Density::Comfortable] {
            assert_eq!(d.spacing().radius, 0);
        }
    }
}
