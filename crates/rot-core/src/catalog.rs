//! The package catalog (`arch/catalog.toml`, installed as
//! `/usr/share/rot/catalog.toml`).
//!
//! One catalog drives installer selections, profile manifests, `rot group`
//! and Software recommendations. Loading always validates.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;
pub const SYSTEM_PATH: &str = "/usr/share/rot/catalog.toml";
/// The catalog this binary was built with; used when no system copy exists.
pub const BUILTIN: &str = include_str!("../../../arch/catalog.toml");

/// Hardware platform identifiers used by `platforms`.
pub const PLATFORMS: [&str; 3] = ["pc", "arm64", "apple-silicon"];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub schema: u32,
    #[serde(rename = "category")]
    pub categories: Vec<Category>,
    #[serde(rename = "group")]
    pub groups: Vec<Group>,
    #[serde(rename = "desktop")]
    pub desktops: Vec<Desktop>,
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    /// Always installed; cannot be deselected.
    #[serde(default)]
    pub required: bool,
    /// Arch repository packages (core/extra/multilib) or pacman groups.
    #[serde(default)]
    pub packages: Vec<String>,
    /// Packages built by Rot (arch/pkgbuilds) and served by the Rot repository.
    #[serde(default)]
    pub rot: Vec<String>,
    /// Packages from a platform repository (Arch Linux ARM, Asahi ALARM).
    #[serde(default)]
    pub external: Vec<String>,
    /// AUR packages: offered, never installed implicitly.
    #[serde(default)]
    pub aur: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub requires_multilib: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Desktop {
    pub id: String,
    pub name: String,
    pub display: Display,
    pub session: String,
    pub login: String,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub aur: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Display {
    Wayland,
    X11,
    None,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub desktop: Option<String>,
    pub groups: Vec<String>,
}

/// Where a package comes from. Shown wherever packages are listed so users
/// always know who maintains what they install.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Arch,
    Rot,
    External,
    Aur,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Arch => "arch",
            Source::Rot => "rot",
            Source::External => "platform",
            Source::Aur => "aur",
        })
    }
}

impl Group {
    pub fn available_on(&self, platform: &str) -> bool {
        self.platforms.is_empty() || self.platforms.iter().any(|p| p == platform)
    }

    /// Every package with its source, in catalog order.
    pub fn all_packages(&self) -> impl Iterator<Item = (&str, Source)> {
        fn tag(v: &[String], s: Source) -> impl Iterator<Item = (&str, Source)> {
            v.iter().map(move |p| (p.as_str(), s))
        }
        tag(&self.packages, Source::Arch)
            .chain(tag(&self.rot, Source::Rot))
            .chain(tag(&self.external, Source::External))
            .chain(tag(&self.aur, Source::Aur))
    }

    /// Packages pacman can install for this group (everything except AUR).
    pub fn repo_packages(&self) -> impl Iterator<Item = &str> {
        self.all_packages()
            .filter(|(_, s)| *s != Source::Aur)
            .map(|(p, _)| p)
    }
}

impl Desktop {
    pub fn available_on(&self, platform: &str) -> bool {
        self.platforms.is_empty() || self.platforms.iter().any(|p| p == platform)
    }
}

/// A validation problem, with the location it refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub at: String,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

/// Arch package naming rules: lowercase alphanumerics and `@._+-`, not
/// starting with `-` or `.`.
pub fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"@._+-".contains(&b))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Catalog> {
        let c: Catalog = toml::from_str(text).context("parsing the catalog")?;
        let problems = c.validate();
        if !problems.is_empty() {
            let list: Vec<String> = problems.iter().map(ToString::to_string).collect();
            anyhow::bail!("the catalog is invalid:\n  {}", list.join("\n  "));
        }
        Ok(c)
    }

    pub fn load(path: &Path) -> Result<Catalog> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Catalog::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    /// The installed system catalog, or the built-in copy.
    pub fn system() -> Result<Catalog> {
        let p = Path::new(SYSTEM_PATH);
        if p.exists() {
            Catalog::load(p)
        } else {
            Catalog::parse(BUILTIN)
        }
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn desktop(&self, id: &str) -> Option<&Desktop> {
        self.desktops.iter().find(|d| d.id == id)
    }

    pub fn profile(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Which groups mention a package.
    pub fn groups_with(&self, package: &str) -> Vec<&Group> {
        self.groups
            .iter()
            .filter(|g| g.all_packages().any(|(p, _)| p == package))
            .collect()
    }

    pub fn validate(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        let mut bad = |at: String, message: String| out.push(Problem { at, message });
        if self.schema != SCHEMA {
            bad(
                "schema".into(),
                format!("expected {SCHEMA}, found {}", self.schema),
            );
        }
        let mut seen = BTreeSet::new();
        let ids = self
            .categories
            .iter()
            .map(|c| ("category", &c.id))
            .chain(self.groups.iter().map(|g| ("group", &g.id)))
            .chain(self.desktops.iter().map(|d| ("desktop", &d.id)))
            .chain(self.profiles.iter().map(|p| ("profile", &p.id)));
        for (kind, id) in ids {
            if !valid_id(id) {
                bad(
                    format!("{kind} {id:?}"),
                    "ids are lowercase letters, digits and '-'".into(),
                );
            }
            if !seen.insert((kind, id.as_str())) {
                bad(format!("{kind} {id}"), "duplicate id".into());
            }
        }
        let categories: BTreeSet<&str> = self.categories.iter().map(|c| c.id.as_str()).collect();
        let check_platforms = |at: &str, ps: &[String], bad: &mut dyn FnMut(String, String)| {
            for p in ps {
                if !PLATFORMS.contains(&p.as_str()) {
                    bad(at.to_string(), format!("unknown platform {p:?}"));
                }
            }
        };
        for g in &self.groups {
            let at = format!("group {}", g.id);
            if !categories.contains(g.category.as_str()) {
                bad(at.clone(), format!("unknown category {:?}", g.category));
            }
            if g.all_packages().next().is_none() {
                bad(at.clone(), "lists no packages".into());
            }
            let mut in_group = BTreeSet::new();
            for (p, _) in g.all_packages() {
                if !valid_package_name(p) {
                    bad(at.clone(), format!("invalid package name {p:?}"));
                }
                if !in_group.insert(p) {
                    bad(at.clone(), format!("{p} is listed twice"));
                }
            }
            check_platforms(&at, &g.platforms, &mut bad);
        }
        for d in &self.desktops {
            let at = format!("desktop {}", d.id);
            for p in d.packages.iter().chain(&d.aur) {
                if !valid_package_name(p) {
                    bad(at.clone(), format!("invalid package name {p:?}"));
                }
            }
            if d.display != Display::None && d.packages.is_empty() {
                bad(at.clone(), "a graphical desktop needs packages".into());
            }
            check_platforms(&at, &d.platforms, &mut bad);
        }
        let required: Vec<&str> = self
            .groups
            .iter()
            .filter(|g| g.required)
            .map(|g| g.id.as_str())
            .collect();
        for p in &self.profiles {
            let at = format!("profile {}", p.id);
            for g in &p.groups {
                if self.group(g).is_none() {
                    bad(at.clone(), format!("unknown group {g:?}"));
                }
            }
            for r in &required {
                if !p.groups.iter().any(|g| g == r) {
                    bad(at.clone(), format!("must include required group {r:?}"));
                }
            }
            if let Some(d) = &p.desktop
                && self.desktop(d).is_none()
            {
                bad(at.clone(), format!("unknown desktop {d:?}"));
            }
        }
        out
    }
}

/// A resolved selection: what the installer or `rot profile apply` will
/// install, grouped by source. Pure; platform and multilib are inputs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Selection {
    pub repo: BTreeSet<String>,
    pub aur: BTreeSet<String>,
    /// Groups skipped, with the reason.
    pub skipped: BTreeMap<String, String>,
}

impl Catalog {
    /// Resolve chosen groups and desktop into package sets.
    /// `excluded` removes individual packages the user deselected.
    pub fn resolve(
        &self,
        groups: &[String],
        desktop: Option<&str>,
        excluded: &BTreeSet<String>,
        platform: &str,
        multilib: bool,
    ) -> Result<Selection> {
        let mut sel = Selection::default();
        for id in groups {
            let g = self
                .group(id)
                .with_context(|| format!("unknown group {id:?}"))?;
            if !g.available_on(platform) {
                sel.skipped
                    .insert(id.clone(), format!("not available on {platform}"));
                continue;
            }
            if g.requires_multilib && !multilib {
                sel.skipped
                    .insert(id.clone(), "needs the multilib repository".into());
                continue;
            }
            for (p, s) in g.all_packages() {
                if excluded.contains(p) {
                    continue;
                }
                match s {
                    Source::Aur => sel.aur.insert(p.to_string()),
                    _ => sel.repo.insert(p.to_string()),
                };
            }
        }
        if let Some(d) = desktop {
            let d = self
                .desktop(d)
                .with_context(|| format!("unknown desktop {d:?}"))?;
            if !d.available_on(platform) {
                anyhow::bail!("{} is not available on {platform}", d.name);
            }
            sel.repo.extend(
                d.packages
                    .iter()
                    .filter(|p| !excluded.contains(*p))
                    .cloned(),
            );
            sel.aur
                .extend(d.aur.iter().filter(|p| !excluded.contains(*p)).cloned());
        }
        Ok(sel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_is_valid() {
        let c = Catalog::parse(BUILTIN).unwrap();
        assert!(c.profile("standard").is_some());
        assert!(c.groups.iter().any(|g| g.required));
    }

    #[test]
    fn package_names() {
        for ok in [
            "linux",
            "lib32-mesa",
            "gst-plugins-good",
            "c++utilities",
            "python3.12",
            "a@b",
        ] {
            assert!(valid_package_name(ok), "{ok}");
        }
        for bad in ["", "-x", ".x", "Firefox", "a b", "a/b"] {
            assert!(!valid_package_name(bad), "{bad}");
        }
    }

    #[test]
    fn validation_reports_references() {
        let mut c = Catalog::parse(BUILTIN).unwrap();
        c.profiles[0].groups.push("nope".into());
        c.profiles[0].desktop = Some("nope".into());
        c.groups[0].category = "nope".into();
        c.groups[1].platforms = vec!["sparc".into()];
        let p = c.validate();
        let msgs: Vec<String> = p.iter().map(ToString::to_string).collect();
        assert!(
            msgs.iter().any(|m| m.contains("unknown group \"nope\"")),
            "{msgs:?}"
        );
        assert!(
            msgs.iter().any(|m| m.contains("unknown desktop")),
            "{msgs:?}"
        );
        assert!(
            msgs.iter().any(|m| m.contains("unknown category")),
            "{msgs:?}"
        );
        assert!(
            msgs.iter().any(|m| m.contains("unknown platform")),
            "{msgs:?}"
        );
    }

    #[test]
    fn duplicate_ids_rejected() {
        let mut c = Catalog::parse(BUILTIN).unwrap();
        let g = c.groups[0].clone();
        c.groups.push(g);
        assert!(c.validate().iter().any(|p| p.message == "duplicate id"));
    }

    #[test]
    fn resolve_respects_platform_multilib_and_exclusions() {
        let c = Catalog::parse(BUILTIN).unwrap();
        let groups: Vec<String> = ["base", "gaming", "asahi", "aur-helper"]
            .map(String::from)
            .to_vec();
        let excl = BTreeSet::from(["man-pages".to_string()]);
        let s = c
            .resolve(&groups, Some("sway"), &excl, "pc", false)
            .unwrap();
        assert!(s.repo.contains("linux") && s.repo.contains("sway"));
        assert!(!s.repo.contains("man-pages"));
        assert!(!s.repo.contains("steam"));
        assert!(s.skipped.contains_key("gaming") && s.skipped.contains_key("asahi"));
        assert!(s.aur.contains("paru") && !s.repo.contains("paru"));
        let s = c.resolve(&groups, None, &excl, "pc", true).unwrap();
        assert!(s.repo.contains("steam"));
    }
}
