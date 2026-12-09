//! Rot's installation engine (headless; shared by the TUI and GUI
//! installers).
//!
//! Discover → Configure → Plan → Validate → Confirm → Execute → Verify.
//! Storage is planned and executed by `rot-storage`; this crate owns the
//! system configuration ([`config::InstallConfig`]), its validation, and the
//! exact contents of every file the installer writes ([`files`]). Every
//! function here is pure.

pub mod config;
pub mod files;
