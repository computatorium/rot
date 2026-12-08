//! Rot management command (`rot`) and installer (`rot-install`).
//!
//! `common` holds what both binaries share: tool lookup, argument-vector
//! process spawning with cancellation, secrets, locking and atomic writes.

pub mod common;
pub mod install;
pub mod manage;
