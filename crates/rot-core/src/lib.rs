//! Rot's headless core: configuration, the package catalog, portable
//! profiles, pacman integration, system health, boot, snapshots and
//! backups. See docs/ARCHITECTURE.md.

pub mod appearance;
pub mod backup;
pub mod boot;
pub mod catalog;
pub mod cli;
pub mod config;
pub mod fmt;
pub mod hardware;
pub mod health;
pub mod locale;
pub mod news;
pub mod pacman;
pub mod profile;
pub mod service;
pub mod snapshot;
pub mod step;
pub mod uri;
pub mod watch;
