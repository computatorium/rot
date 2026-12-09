//! System primitives shared by every headless Rot component.
//!
//! No graphical, Wayland or TUI dependencies may enter this crate: the CLI,
//! the installer engine and the privileged storage helper all link it.
//!
//! Every `libc` call and every `unsafe` block of the headless crates lives
//! here (and in `rot-base`'s allocator and `rot-wm`'s DRM/EGL); callers see
//! safe functions only.

#![allow(unsafe_code)]

pub mod cancel;
pub mod fsutil;
pub mod hw;
pub mod inotify;
pub mod ipc;
pub mod locale;
pub mod lock;
pub mod poll;
pub mod process;
pub mod secret;
pub mod signal;
pub mod sysconf;
pub mod term;
pub mod tools;
pub mod user;
