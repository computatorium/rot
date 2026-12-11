//! `/etc/rot/release.json`: local release, host and effective settings
//! metadata written by the NixOS module (modules/base/management.nix).
//! Reading it needs no Nix evaluation and no network.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

pub const RELEASE_JSON: &str = "/etc/rot/release.json";

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputInfo {
    pub rev: Option<String>,
    pub nar_hash: Option<String>,
    pub last_modified: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    /// Attribute name under `nixosConfigurations`.
    pub name: String,
    /// Host flake directory, normally /etc/nixos.
    pub flake: PathBuf,
    /// Input that follows the Rot release (normally "rot").
    pub input: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub name: String,
    pub version: String,
    pub flake_url: Option<String>,
    pub rev: Option<String>,
    pub nixpkgs: InputInfo,
    pub apple_silicon: InputInfo,
    pub platform: String,
    pub desktop: String,
    pub theme: String,
    pub mode: String,
    /// The settings below are absent from releases before rot.json existed;
    /// `groups` being present means all of them are.
    #[serde(default)]
    pub splash: Option<bool>,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub nvidia: Option<String>,
    #[serde(default)]
    pub laptop: Option<bool>,
    /// Ids of the enabled application groups, sorted.
    #[serde(default)]
    pub groups: Option<Vec<String>>,
    pub state_version: String,
    pub host: HostInfo,
}

impl ReleaseInfo {
    /// Whether this metadata records every effective Rot setting (desktop,
    /// appearance, splash, hardware choices and enabled groups).
    pub fn has_settings(&self) -> bool {
        self.groups.is_some()
    }

    pub fn load() -> Result<ReleaseInfo> {
        Self::load_from(Path::new(RELEASE_JSON))
    }

    /// What a built system carries in `<toplevel>/rot/release.json`.
    pub fn of_generation(toplevel: &Path) -> Result<ReleaseInfo> {
        Self::load_from(&toplevel.join("rot/release.json"))
    }

    pub fn load_from(path: &Path) -> Result<ReleaseInfo> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {} (is this a Rot system?)", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}
