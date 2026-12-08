//! Plain data from `/etc/rot/catalog.json`; no Nix evaluation happens while the user selects.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

pub const CATALOG_JSON: &str = "/etc/rot/catalog.json";

pub const SCHEMA: u32 = 1;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub schema: u32,
    pub categories: Vec<Category>,
    pub desktops: Vec<Desktop>,
    pub groups: Vec<Group>,
    pub themes: Vec<Theme>,
    pub machines: Vec<Machine>,
    pub release: Release,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Lean,
    Full,
    Console,
}

impl Preset {
    pub fn as_str(self) -> &'static str {
        match self {
            Preset::Lean => "lean",
            Preset::Full => "full",
            Preset::Console => "console",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Display {
    Wayland,
    X11,
    None,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Desktop {
    pub id: String,
    pub name: String,
    pub description: String,
    pub preset: Preset,
    pub display: Display,
    pub session: Option<String>,
    pub login: String,
    pub platforms: Vec<String>,
    pub themes: Vec<String>,
    pub default_theme: String,
    #[serde(default)]
    pub provides: BTreeMap<String, String>,
    #[serde(default)]
    pub protected: Vec<String>,
}

impl Desktop {
    pub fn graphical(&self) -> bool {
        self.preset != Preset::Console
    }

    pub fn supports(&self, system: &str) -> bool {
        self.platforms.iter().any(|p| p == system)
    }

    pub fn display_name(&self) -> &'static str {
        match self.display {
            Display::Wayland => "Wayland",
            Display::X11 => "X11",
            Display::None => "text console",
        }
    }

    pub fn login_name(&self) -> String {
        match self.login.as_str() {
            "greetd" => "greetd with a text greeter".to_string(),
            "sddm" => "SDDM".to_string(),
            "gdm" => "GDM".to_string(),
            "lightdm" => "LightDM".to_string(),
            "none" => "console login".to_string(),
            other => other.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct GroupDefaults {
    #[serde(default)]
    pub lean: bool,
    #[serde(default)]
    pub full: bool,
    #[serde(default)]
    pub console: bool,
}

impl GroupDefaults {
    pub fn for_preset(&self, p: Preset) -> bool {
        match p {
            Preset::Lean => self.lean,
            Preset::Full => self.full,
            Preset::Console => self.console,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub graphical: bool,
    pub platforms: Vec<String>,
    pub defaults: GroupDefaults,
    #[serde(default)]
    pub hardware: Vec<String>,
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
}

impl Group {
    pub fn supports(&self, system: &str) -> bool {
        self.platforms.iter().any(|p| p == system)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub modes: Vec<String>,
    pub desktops: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineMatch {
    /// A device-tree `compatible` string (Apple Silicon).
    #[serde(default)]
    pub compatible: Option<String>,
    /// A DMI product name (`/sys/class/dmi/id/product_name`), exact match.
    #[serde(default)]
    pub product_name: Option<String>,
}

impl MachineMatch {
    pub fn is_empty(&self) -> bool {
        self.compatible.is_none() && self.product_name.is_none()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct InternalDisplay {
    pub name: String,
    pub scale: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub platform: String,
    #[serde(rename = "match", default)]
    pub matcher: MachineMatch,
    #[serde(default)]
    pub laptop: bool,
    #[serde(default)]
    pub internal_display: Option<InternalDisplay>,
    #[serde(default)]
    pub touch_bar: bool,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockSeed {
    pub rev: Option<String>,
    pub nar_hash: Option<String>,
    pub last_modified: Option<i64>,
}

impl LockSeed {
    pub fn complete(&self) -> bool {
        self.rev.is_some() && self.nar_hash.is_some() && self.last_modified.is_some()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub flake_url: Option<String>,
    pub rev: Option<String>,
    pub nar_hash: Option<String>,
    pub last_modified: Option<i64>,
    #[serde(default)]
    pub nixpkgs: LockSeed,
    #[serde(default)]
    pub apple_silicon: LockSeed,
    /// Optional; the installer falls back to the live system's NixOS release.
    #[serde(default)]
    pub state_version: Option<String>,
}

impl Release {
    /// Whether a complete `flake.lock` can be written without network access.
    pub fn lock_seed_complete(&self) -> bool {
        self.rev.is_some()
            && self.nar_hash.is_some()
            && self.last_modified.is_some()
            && self.nixpkgs.complete()
            && self.apple_silicon.complete()
    }
}

impl Catalog {
    pub fn load(path: &Path) -> Result<Catalog> {
        let text = std::fs::read_to_string(path).with_context(|| {
            format!(
                "reading the Rot catalog {} (installer images provide it; pass --catalog PATH otherwise)",
                path.display()
            )
        })?;
        let catalog: Catalog = serde_json::from_str(&text)
            .with_context(|| format!("parsing the Rot catalog {}", path.display()))?;
        catalog
            .validate()
            .with_context(|| format!("invalid Rot catalog {}", path.display()))?;
        Ok(catalog)
    }

    /// Check internal consistency so that every later lookup can rely on it.
    pub fn validate(&self) -> Result<()> {
        if self.schema != SCHEMA {
            bail!(
                "catalog schema {} is not supported by this installer (expected {SCHEMA})",
                self.schema
            );
        }
        fn unique<'a>(
            what: &str,
            ids: impl Iterator<Item = &'a String>,
        ) -> Result<BTreeSet<&'a str>> {
            let mut seen = BTreeSet::new();
            for id in ids {
                if id.is_empty() {
                    bail!("a {what} has an empty id");
                }
                if !seen.insert(id.as_str()) {
                    bail!("duplicate {what} id `{id}`");
                }
            }
            Ok(seen)
        }
        let categories = unique("category", self.categories.iter().map(|c| &c.id))?;
        let desktops = unique("desktop", self.desktops.iter().map(|d| &d.id))?;
        let groups = unique("group", self.groups.iter().map(|g| &g.id))?;
        let themes = unique("theme", self.themes.iter().map(|t| &t.id))?;
        unique("machine", self.machines.iter().map(|m| &m.id))?;

        if desktops.is_empty() {
            bail!("the catalog defines no desktop profiles");
        }
        for d in &self.desktops {
            if d.themes.is_empty() {
                bail!("desktop `{}` offers no theme", d.id);
            }
            for t in &d.themes {
                if !themes.contains(t.as_str()) {
                    bail!("desktop `{}` refers to unknown theme `{t}`", d.id);
                }
            }
            if !d.themes.contains(&d.default_theme) {
                bail!(
                    "desktop `{}` has default theme `{}` that it does not offer",
                    d.id,
                    d.default_theme
                );
            }
            for g in d.provides.keys() {
                if !groups.contains(g.as_str()) {
                    bail!("desktop `{}` provides unknown group `{g}`", d.id);
                }
            }
            if d.graphical() && d.session.is_none() {
                bail!("graphical desktop `{}` has no session id", d.id);
            }
        }
        for g in &self.groups {
            if !categories.contains(g.category.as_str()) {
                bail!("group `{}` is in unknown category `{}`", g.id, g.category);
            }
        }
        for t in &self.themes {
            if let Some(ds) = &t.desktops {
                for d in ds {
                    if !desktops.contains(d.as_str()) {
                        bail!("theme `{}` refers to unknown desktop `{d}`", t.id);
                    }
                }
            }
        }
        for m in &self.machines {
            if m.platform != "pc" && m.platform != "apple-silicon" {
                bail!("machine `{}` has unknown platform `{}`", m.id, m.platform);
            }
            if let Some(d) = &m.internal_display
                && !(d.scale > 0.0 && d.scale <= 4.0)
            {
                bail!(
                    "machine `{}` has an implausible display scale {}",
                    m.id,
                    d.scale
                );
            }
        }
        if self.release.version.trim().is_empty() {
            bail!("the catalog release has no version");
        }
        Ok(())
    }

    pub fn desktop(&self, id: &str) -> Option<&Desktop> {
        self.desktops.iter().find(|d| d.id == id)
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn theme(&self, id: &str) -> Option<&Theme> {
        self.themes.iter().find(|t| t.id == id)
    }

    pub fn machine(&self, id: &str) -> Option<&Machine> {
        self.machines.iter().find(|m| m.id == id)
    }

    pub fn category_name<'a>(&'a self, id: &'a str) -> &'a str {
        self.categories
            .iter()
            .find(|c| c.id == id)
            .map(|c| c.name.as_str())
            .unwrap_or(id)
    }

    pub fn default_desktop(&self, system: &str) -> Option<&Desktop> {
        self.desktop("sway")
            .filter(|d| d.supports(system))
            .or_else(|| self.desktops.iter().find(|d| d.supports(system)))
    }

    pub fn theme_applicable(&self, desktop: &Desktop, theme: &str) -> bool {
        desktop.themes.iter().any(|t| t == theme)
            && self.theme(theme).is_some_and(|t| {
                t.desktops
                    .as_ref()
                    .is_none_or(|ds| ds.iter().any(|d| d == &desktop.id))
            })
    }
}
