//! Locating packaged helper programs.
//!
//! The Nix wrappers set `ROT_TOOLS_PATH` to the bin directories of the exact
//! packages Rot was built with. Those are searched first; `PATH` is only a
//! fallback for development builds. Programs are always spawned by absolute
//! path with an argument vector, never through a shell.

use std::env;
use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Default location of the NixOS setuid `sudo` wrapper.
pub const DEFAULT_SUDO: &str = "/run/wrappers/bin/sudo";

pub fn is_executable(path: &Path) -> bool {
    path.metadata()
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn search(dirs: &OsStr, name: &str) -> Option<PathBuf> {
    env::split_paths(dirs)
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

/// Resolve a helper program by name: `ROT_TOOLS_PATH`, then `PATH`.
/// Absolute paths are returned unchanged if executable.
pub fn find(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return is_executable(p).then(|| p.to_path_buf());
    }
    if let Some(dirs) = env::var_os("ROT_TOOLS_PATH")
        && let Some(found) = search(&dirs, name)
    {
        return Some(found);
    }
    env::var_os("PATH").and_then(|dirs| search(&dirs, name))
}

/// Like [`find`], with an error naming the missing program.
pub fn require(name: &str) -> anyhow::Result<PathBuf> {
    find(name).ok_or_else(|| {
        anyhow::anyhow!("required program `{name}` was not found in the packaged tool set or PATH")
    })
}

/// Path of the privilege-elevation program (`ROT_SUDO`, default the NixOS wrapper).
pub fn sudo() -> PathBuf {
    env::var_os("ROT_SUDO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SUDO))
}

/// Whether the current process already runs as root.
pub fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}
