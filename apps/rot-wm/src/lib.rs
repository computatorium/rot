//! The parts of rot-wm other programs share: `wm.toml` parsing and
//! validation (including the xkb keymap check), so Rot Settings can refuse
//! a bad value before writing it. Nothing here touches Wayland, DRM or
//! input devices; the only native dependency is libxkbcommon.

pub mod action;
pub mod config;

pub use config::{validate_config_text, validate_layers};
