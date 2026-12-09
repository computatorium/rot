//! Helpers shared by Rot's desktop programs.
//!
//! - [`entry`]: Desktop Entry discovery and parsing (launcher, Settings).
//! - [`abus`]: async zbus on one thread: one connection per bus with the
//!   executor driven by the caller, supervised reconnects and signal-driven
//!   reads (rot-shell).
//! - [`backend`]: the resilient D-Bus and `pactl subscribe` workers of the
//!   shell's modules and Settings' pages: capped exponential backoff, one
//!   log line per state change, services waited for through
//!   `NameOwnerChanged`.

pub mod abus;
pub mod audio;
pub mod backend;
pub mod entry;

pub use entry::{
    Entry, app_dirs, current_desktops, env_locale, expand_field_codes, find_files, load_all,
    locale_keys, parse, split_exec,
};
