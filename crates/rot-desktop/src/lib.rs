//! Services shared by Rot's desktop programs: one implementation per
//! concern.
//!
//! - [`entry`]: Desktop Entry discovery and parsing.
//! - [`launch`]: starting applications (through rot-wm or detached),
//!   the Default-applications "Terminal" role, opening files.
//! - [`mime`]: file types (shared-mime-info), default applications and
//!   candidates per type (`mimeapps.list`).
//! - [`icons`]: freedesktop icon theme lookup.
//! - [`wm`]: the rot-wm IPC client.
//! - [`abus`]: async zbus on one thread: one connection per bus with the
//!   executor driven by the caller, supervised reconnects and signal-driven
//!   reads; [`upower`] and [`nm`] read UPower and NetworkManager on it.
//! - [`audio`]: the volume reader and the `pactl subscribe` follower.
//! - [`notify`]: desktop notifications (windowless components report
//!   problems this way).
//! - [`secrets`]: the Secret Service (keyrings, items, prompts) on an
//!   [`abus`] connection.
//! - [`backend`]: [`backend::Backoff`] and [`backend::Reporter`].

pub mod abus;
pub mod audio;
pub mod backend;
pub mod entry;
pub mod icons;
pub mod launch;
pub mod mime;
pub mod nm;
pub mod notify;
pub mod secrets;
pub mod upower;
pub mod wm;

pub use entry::{
    Entry, app_dirs, current_desktops, data_dirs, env_locale, file_uri, find_files, load_all,
    load_apps, load_id, locale_keys, parse, percent_decode_bytes, percent_decode_path,
    percent_encode, percent_encode_bytes, split_exec,
};
