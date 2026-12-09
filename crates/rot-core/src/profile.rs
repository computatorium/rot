//! Portable Rot profiles.
//!
//! A profile is a directory with `profile.toml` (selected catalog groups,
//! extra packages, desktop) and `config/`, a copy of chosen trees under
//! `~/.config` (always `rot/`, plus anything the user adds). Machine state
//! — hostnames, disk and hardware ids, secrets — is never exported; files
//! that look like credentials are refused.
//!
//! Import is read → validate → [`diff`] → preview → apply on confirmation.
//! Rot remains mutable Arch: a profile describes a desired selection, it
//! does not pin versions or make the system immutable.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, valid_package_name};

pub const SCHEMA: u32 = 1;
pub const FILE: &str = "profile.toml";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema: u32,
    pub name: String,
    #[serde(default)]
    pub desktop: Option<String>,
    /// Catalog groups.
    #[serde(default)]
    pub groups: BTreeSet<String>,
    /// Packages deselected from those groups.
    #[serde(default)]
    pub excluded: BTreeSet<String>,
    /// Explicitly installed repository packages outside any selected group.
    #[serde(default)]
    pub packages: BTreeSet<String>,
    /// AUR packages (installed only through paru, after confirmation).
    #[serde(default)]
    pub aur: BTreeSet<String>,
    /// Configuration trees relative to `~/.config`, copied under `config/`.
    #[serde(default)]
    pub config: BTreeSet<String>,
}

/// File names never exported, whatever directory they appear in.
const SECRET_PATTERNS: &[&str] = &[
    "id_rsa",
    "id_ed25519",
    ".netrc",
    "credentials",
    "secrets",
    "token",
    ".pem",
    ".key",
    "keyring",
    "cookies",
];

pub fn looks_secret(path: &Path) -> bool {
    let n = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    SECRET_PATTERNS.iter().any(|p| n.contains(p))
}

impl Profile {
    pub fn validate(&self, catalog: &Catalog) -> Vec<String> {
        let mut out = Vec::new();
        if self.schema != SCHEMA {
            out.push(format!(
                "schema {} is not supported (expected {SCHEMA})",
                self.schema
            ));
        }
        for g in &self.groups {
            if catalog.group(g).is_none() {
                out.push(format!("unknown group {g:?}"));
            }
        }
        if let Some(d) = &self.desktop
            && catalog.desktop(d).is_none()
        {
            out.push(format!("unknown desktop {d:?}"));
        }
        for p in self.packages.iter().chain(&self.aur).chain(&self.excluded) {
            if !valid_package_name(p) {
                out.push(format!("invalid package name {p:?}"));
            }
        }
        for c in &self.config {
            let p = Path::new(c);
            if c.trim().is_empty()
                || p.is_absolute()
                || p.components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                out.push(format!(
                    "config path {c:?} must be relative to ~/.config without '..'"
                ));
            }
        }
        out
    }

    pub fn load(dir: &Path) -> Result<Profile> {
        let f = dir.join(FILE);
        let text = rot_sys::fsutil::read_capped(&f, rot_sys::fsutil::READ_OPT_MAX)?;
        toml::from_str(&text).with_context(|| format!("parsing {}", f.display()))
    }

    /// Capture the running system: groups fully installed, explicit packages
    /// not covered by them, foreign packages as AUR.
    pub fn capture(
        name: &str,
        catalog: &Catalog,
        explicit: &BTreeSet<String>,
        installed: &BTreeSet<String>,
        foreign: &BTreeSet<String>,
        desktop: Option<String>,
    ) -> Profile {
        let mut groups = BTreeSet::new();
        let mut covered = BTreeSet::new();
        for g in &catalog.groups {
            let pkgs: Vec<&str> = g.repo_packages().collect();
            if !pkgs.is_empty() && pkgs.iter().all(|p| installed.contains(*p)) {
                groups.insert(g.id.clone());
                covered.extend(pkgs.iter().map(|p| p.to_string()));
            }
        }
        Profile {
            schema: SCHEMA,
            name: name.into(),
            desktop,
            groups,
            excluded: BTreeSet::new(),
            packages: explicit
                .iter()
                .filter(|p| !covered.contains(*p) && !foreign.contains(*p))
                .cloned()
                .collect(),
            // Locally built packages that the catalog says come from Rot's
            // repository are not AUR packages.
            aur: foreign
                .iter()
                .filter(|p| {
                    !covered.contains(*p) && catalog.groups.iter().all(|g| !g.rot.contains(*p))
                })
                .cloned()
                .collect(),
            config: BTreeSet::from(["rot".to_string()]),
        }
    }

    /// Write `profile.toml` and copy config trees from `config_home`.
    /// Returns files skipped because they look like secrets.
    pub fn export(&self, dir: &Path, config_home: &Path) -> Result<Vec<PathBuf>> {
        if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
            bail!("{} exists and is not empty", dir.display());
        }
        std::fs::create_dir_all(dir)?;
        rot_sys::fsutil::atomic_write(
            &dir.join(FILE),
            toml::to_string_pretty(self)?.as_bytes(),
            0o644,
        )?;
        let mut skipped = Vec::new();
        for c in &self.config {
            let src = config_home.join(c);
            if src.exists() {
                copy_tree(&src, &dir.join("config").join(c), &mut skipped)?;
            }
        }
        Ok(skipped)
    }
}

/// Every regular file the profile would copy, relative to its `config/`
/// directory. Refuses symlinks and special files anywhere in the tree, so
/// nothing outside the profile can be read and nothing can hang.
pub fn config_files(profile: &Profile, dir: &Path) -> Result<Vec<PathBuf>> {
    fn walk(root: &Path, rel: &Path, out: &mut Vec<PathBuf>, depth: u32) -> Result<()> {
        let p = root.join(rel);
        let m =
            std::fs::symlink_metadata(&p).with_context(|| format!("reading {}", p.display()))?;
        if m.file_type().is_symlink() {
            bail!(
                "{} is a symbolic link; profiles may only contain regular files",
                p.display()
            );
        } else if m.is_dir() {
            if depth > 32 {
                bail!("{} is nested too deeply", p.display());
            }
            let mut entries: Vec<_> = std::fs::read_dir(&p)?.collect::<std::io::Result<_>>()?;
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                walk(root, &rel.join(e.file_name()), out, depth + 1)?;
            }
        } else if m.is_file() {
            out.push(rel.to_path_buf());
        } else {
            bail!("{} is not a regular file", p.display());
        }
        Ok(())
    }
    let root = dir.join("config");
    if let Ok(m) = std::fs::symlink_metadata(&root)
        && m.file_type().is_symlink()
    {
        bail!("{} is a symbolic link", root.display());
    }
    let mut out = Vec::new();
    for c in &profile.config {
        if std::fs::symlink_metadata(root.join(c)).is_ok() {
            walk(&root, Path::new(c), &mut out, 0)?;
        }
    }
    Ok(out)
}

fn contains_private_key(path: &Path) -> bool {
    rot_sys::fsutil::read_bytes_capped(path, 4 << 20)
        .is_ok_and(|b| b.windows(11).any(|w| w == b"PRIVATE KEY"))
}

fn copy_tree(src: &Path, dst: &Path, skipped: &mut Vec<PathBuf>) -> Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        // Symlinks usually point into machine-specific places; skip them.
        skipped.push(src.to_path_buf());
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_tree(&e.path(), &dst.join(e.file_name()), skipped)?;
        }
    } else if looks_secret(src) || contains_private_key(src) {
        skipped.push(src.to_path_buf());
    } else if meta.is_file() {
        std::fs::copy(src, dst).with_context(|| format!("copying {}", src.display()))?;
    }
    Ok(())
}

/// What applying a profile would change. Nothing is removed implicitly:
/// packages the profile lacks are reported, not uninstalled.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Diff {
    pub install: BTreeSet<String>,
    pub install_aur: BTreeSet<String>,
    pub not_in_profile: BTreeSet<String>,
    pub skipped_groups: Vec<(String, String)>,
    pub desktop_change: Option<(Option<String>, Option<String>)>,
}

pub fn diff(
    profile: &Profile,
    catalog: &Catalog,
    installed: &BTreeSet<String>,
    explicit: &BTreeSet<String>,
    current_desktop: Option<&str>,
    platform: &str,
    multilib: bool,
) -> Result<Diff> {
    let groups: Vec<String> = profile.groups.iter().cloned().collect();
    let sel = catalog.resolve(
        &groups,
        profile.desktop.as_deref(),
        &profile.excluded,
        platform,
        multilib,
    )?;
    let wanted: BTreeSet<String> = sel.repo.union(&profile.packages).cloned().collect();
    let wanted_aur: BTreeSet<String> = sel.aur.union(&profile.aur).cloned().collect();
    Ok(Diff {
        install: wanted.difference(installed).cloned().collect(),
        install_aur: wanted_aur.difference(installed).cloned().collect(),
        not_in_profile: explicit
            .iter()
            .filter(|p| !wanted.contains(*p) && !wanted_aur.contains(*p))
            .cloned()
            .collect(),
        skipped_groups: sel.skipped.into_iter().collect(),
        desktop_change: (profile.desktop.as_deref() != current_desktop)
            .then(|| (current_desktop.map(String::from), profile.desktop.clone())),
    })
}

