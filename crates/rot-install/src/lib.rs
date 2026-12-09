//! Rot's installation engine (headless; shared by the TUI and GUI
//! installers).
//!
//! Discover → Configure → Plan → Validate → Confirm → Execute → Verify.
//! Storage is planned and executed by `rot-storage`; this crate owns the
//! system configuration ([`config::InstallConfig`]), its validation, the
//! exact contents of every file the installer writes ([`files`]), the
//! ordered installation steps after storage ([`system`]) and the facts read
//! from the live system ([`facts`]). Everything except [`facts`] and
//! [`system::TargetFiles::read`] is pure.

pub mod config;
pub mod facts;
pub mod files;
pub mod layer;
pub mod system;
