//! Rot design tokens: palettes, Base16/Base24 import and outward theme
//! rendering.
//!
//! Pure: no filesystem access except the explicit `load*` functions, no GUI
//! dependencies. See `docs/ARCHITECTURE.md` ("Theme tokens").

mod color;
mod error;
mod palette;
mod render;
mod scheme;
mod space;
mod tokens;

pub use color::{ColorError, Rgba};
pub use error::ThemeError;
pub use palette::{PALETTE_SCHEMA, Palette, Roles, Variants};
pub use render::{Extra, RenderError, render};
pub use scheme::{Scheme, SchemeKind, SchemeSource, Schemes};
pub use space::{CSS_NAMES, CssFormat, Hsl, Hsv, Lab, Oklab, Oklch};
pub use tokens::{
    AccentSetting, Density, Easing, Mode, ModeSetting, Motion, Overrides, Spacing, TextRole,
    Tokens, Typography, WEIGHT_REGULAR, WEIGHT_STRONG,
};
