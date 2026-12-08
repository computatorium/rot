//! Local NixOS system state, read from symlinks only (no Nix, no root):
//! the booted system, the active userspace, the system profile target (the
//! default for the next boot) and the retained generations.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::common::fsutil;

pub const PROFILE: &str = "/nix/var/nix/profiles/system";
pub const BOOTED: &str = "/run/booted-system";
pub const ACTIVE: &str = "/run/current-system";

/// A retained system generation (`/nix/var/nix/profiles/system-<id>-link`).
#[derive(Clone, Debug)]
pub struct Generation {
    pub id: u64,
    /// Resolved store path; `None` if the link is dangling.
    pub path: Option<PathBuf>,
    /// Creation time of the link (Unix seconds), as Nix records it.
    pub created: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct SystemState {
    pub booted: Option<PathBuf>,
    pub active: Option<PathBuf>,
    /// Generation the profile points to (next boot default).
    pub target_id: Option<u64>,
    pub target: Option<PathBuf>,
    /// Ascending by id.
    pub generations: Vec<Generation>,
}

impl SystemState {
    pub fn read() -> Result<SystemState> {
        let profile = Path::new(PROFILE);
        Ok(SystemState {
            booted: fs::canonicalize(BOOTED).ok(),
            active: fs::canonicalize(ACTIVE).ok(),
            target_id: profile_generation(profile),
            target: fs::canonicalize(profile).ok(),
            generations: list_generations(profile)?,
        })
    }

    pub fn generation(&self, id: u64) -> Option<&Generation> {
        self.generations.iter().find(|g| g.id == id)
    }

    /// Generation number of a system closure: the profile target if it is
    /// that closure, otherwise the newest generation with that closure.
    pub fn generation_of(&self, path: &Path) -> Option<u64> {
        if self.target.as_deref() == Some(path) {
            return self.target_id;
        }
        self.generations
            .iter()
            .rev()
            .find(|g| g.path.as_deref() == Some(path))
            .map(|g| g.id)
    }

    /// The generation `nix-env --rollback` (and so `nixos-rebuild
    /// --rollback`) selects: the newest one below the profile target.
    pub fn previous_of_target(&self) -> Option<&Generation> {
        let target = self.target_id?;
        self.generations.iter().rev().find(|g| g.id < target)
    }
}

fn parse_link_name(profile_name: &str, file: &str) -> Option<u64> {
    file.strip_prefix(profile_name)?
        .strip_prefix('-')?
        .strip_suffix("-link")?
        .parse()
        .ok()
}

/// Generation number the profile symlink points to.
pub fn profile_generation(profile: &Path) -> Option<u64> {
    let name = profile.file_name()?.to_str()?;
    let target = fs::read_link(profile).ok()?;
    parse_link_name(name, target.file_name()?.to_str()?)
}

pub fn list_generations(profile: &Path) -> Result<Vec<Generation>> {
    let dir = profile
        .parent()
        .with_context(|| format!("{} has no parent directory", profile.display()))?;
    let name = profile
        .file_name()
        .and_then(|n| n.to_str())
        .with_context(|| format!("{} has no usable file name", profile.display()))?;
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("listing {}", dir.display()))?;
        let file = entry.file_name();
        let Some(id) = file.to_str().and_then(|f| parse_link_name(name, f)) else {
            continue;
        };
        out.push(Generation {
            id,
            path: fs::canonicalize(entry.path()).ok(),
            created: fs::symlink_metadata(entry.path()).ok().map(|m| m.mtime()),
        });
    }
    out.sort_by_key(|g| g.id);
    Ok(out)
}

/// NixOS version label of a system closure (`<system>/nixos-version`).
pub fn nixos_label(system: &Path) -> Option<String> {
    fsutil::read_attr(system.join("nixos-version")).filter(|s| !s.is_empty())
}

/// Whether a path looks like a NixOS system closure.
pub fn is_system(path: &Path) -> bool {
    path.join("nixos-version").is_file() && path.join("bin/switch-to-configuration").exists()
}

/// The host flake source recorded in a generation (`<system>/rot/host-source`).
pub fn host_source(system: &Path) -> Option<PathBuf> {
    fs::canonicalize(system.join("rot/host-source"))
        .ok()
        .filter(|p| p.is_dir())
}
