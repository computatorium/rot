//! Helpers shared by Rot's desktop programs.
//!
//! - [`entry`]: Desktop Entry discovery and parsing (launcher, Settings).
//! - [`abus`]: async zbus on one thread: one connection per bus with the
//!   executor driven by the caller, supervised reconnects and signal-driven
//!   reads (rot-shell, rot-settings).
//! - [`backend`]: [`backend::Backoff`], [`backend::Reporter`] and the
//!   `pactl subscribe` supervisor (Settings' Sound page).

pub mod abus;
pub mod audio;
pub mod backend;
pub mod entry;

pub use entry::{
    Entry, app_dirs, current_desktops, env_locale, file_uri, find_files, load_all, locale_keys,
    parse, percent_decode_bytes, percent_decode_path, percent_encode, percent_encode_bytes,
    split_exec,
};
