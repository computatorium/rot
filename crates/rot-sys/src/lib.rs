//! System primitives shared by every headless Rot component.
//!
//! No graphical, Wayland or TUI dependencies may enter this crate: the CLI,
//! the installer engine and the privileged storage helper all link it.

pub mod cancel;
pub mod fsutil;
pub mod hw;
pub mod lock;
pub mod process;
pub mod secret;
pub mod tools;
pub mod watch;
