//! Hardware discovery from sysfs, procfs and read-only helper programs.
//!
//! Shared by the installer, `rot hardware`, `rot doctor`, Settings and
//! Monitor. Discovery is unprivileged and never mutates anything.

pub mod devices;
pub mod nvidia;
pub mod system;
