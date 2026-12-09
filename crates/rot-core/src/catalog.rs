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
    #[serde(rename = "repository", default)]
    pub repositories: Vec<Repository>,
    #[serde(rename = "category")]
    pub categories: Vec<Category>,
    #[serde(rename = "group")]
    pub groups: Vec<Group>,
    #[serde(rename = "desktop")]
    pub desktops: Vec<Desktop>,
    #[serde(rename = "profile")]
    pub profiles: Vec<Profile>,
}

/// A pacman repository beyond Arch's own, for some platforms.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub id: String,
    pub name: String,
    pub platforms: Vec<String>,
    /// `Server =` lines; may use pacman's `$arch` and `$repo`.
    pub servers: Vec<String>,
    /// Package holding the repository's signing keys.
    pub keyring: String,
    /// Listed before Arch's repositories so its packages take precedence.
    #[serde(default)]
    pub first: bool,
    /// Whether the repository is live. Unpublished repositories are never
    /// written to an installed system's pacman.conf.
    #[serde(default = "published_default")]
    pub published: bool,
    /// Repository names served from these servers instead of Arch's mirrors
    /// on these platforms (Arch Linux ARM's core/extra).
    #[serde(default)]
    pub replaces_arch: Vec<String>,
}

fn published_default() -> bool {
    true
}

impl Repository {
    /// The pacman.conf sections for this repository.
    pub fn pacman_conf(&self) -> String {
        let names: Vec<&str> = if self.replaces_arch.is_empty() {
            vec![self.id.as_str()]
        } else {
            self.replaces_arch.iter().map(String::as_str).collect()
        };
        let mut out = String::new();
        for n in names {
            out.push_str(&format!("[{n}]\n"));
            for s in &self.servers {
                out.push_str(&format!("Server = {s}\n"));
            }
            out.push('\n');
        }
        out
    }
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
    /// Kernel headers belonging to this (kernel) group, added when any
    /// selected group `needs_headers` (DKMS modules).
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub needs_headers: bool,
    /// Per-package platform restrictions within the group.
    #[serde(default)]
    pub only: BTreeMap<String, Vec<String>>,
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
    /// Packages built by Rot (arch/pkgbuilds), e.g. the Rot session itself.
    #[serde(default)]
    pub rot: Vec<String>,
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

    /// Whether one of this group's packages is built for `platform`.
    pub fn package_on(&self, package: &str, platform: &str) -> bool {
        self.only
            .get(package)
            .is_none_or(|ps| ps.iter().any(|p| p == platform))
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

pub fn rot_packages(catalog: &Catalog) -> Vec<String> {
    let set: BTreeSet<&String> = catalog
        .groups
        .iter()
        .flat_map(|g| &g.rot)
        .chain(catalog.desktops.iter().flat_map(|d| &d.rot))
        .collect();
    set.into_iter().cloned().collect()
}

/// makepkg's package-name rule: ASCII alphanumerics and `@._+-`, not
/// starting with `-` or `.`.
pub fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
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
        let text = rot_sys::fsutil::read_capped(path, rot_sys::fsutil::READ_OPT_MAX)?;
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

    /// Repositories to configure on a platform, in pacman.conf order
    /// relative to Arch's (`first` ones go before).
    pub fn repositories_for(&self, platform: &str) -> Vec<&Repository> {
        let mut v: Vec<&Repository> = self
            .repositories
            .iter()
            .filter(|r| r.published && r.platforms.iter().any(|p| p == platform))
            .collect();
        v.sort_by_key(|r| !r.first);
        v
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
            .repositories
            .iter()
            .map(|r| ("repository", &r.id))
            .chain(self.categories.iter().map(|c| ("category", &c.id)))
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
        let mut homes: BTreeMap<&str, &str> = BTreeMap::new();
        let rot_lists = self
            .groups
            .iter()
            .map(|g| (g.id.as_str(), &g.rot))
            .chain(self.desktops.iter().map(|d| (d.id.as_str(), &d.rot)));
        for (id, rot) in rot_lists {
            for p in rot {
                if let Some(first) = homes.insert(p, id) {
                    bad(
                        format!("rot package {p}"),
                        format!("listed in both {first} and {id}; a Rot package has one place"),
                    );
                }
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
        for r in &self.repositories {
            let at = format!("repository {}", r.id);
            check_platforms(&at, &r.platforms, &mut bad);
            if r.servers.is_empty() || r.servers.iter().any(|s| !s.starts_with("http")) {
                bad(at.clone(), "needs http(s) servers".into());
            }
            if !valid_package_name(&r.keyring) {
                bad(
                    at.clone(),
                    format!("invalid keyring package {:?}", r.keyring),
                );
            }
        }
        for g in &self.groups {
            let at = format!("group {}", g.id);
            if !g.external.is_empty() {
                let plats: Vec<&str> = if g.platforms.is_empty() {
                    PLATFORMS.to_vec()
                } else {
                    g.platforms.iter().map(String::as_str).collect()
                };
                for p in plats {
                    let served = self
                        .repositories
                        .iter()
                        .any(|r| r.id != "rot" && r.platforms.iter().any(|x| x == p));
                    if !served {
                        bad(
                            at.clone(),
                            format!("platform packages on {p} need a repository for {p}"),
                        );
                    }
                }
            }
            if !categories.contains(g.category.as_str()) {
                bad(at.clone(), format!("unknown category {:?}", g.category));
            }
            if g.all_packages().next().is_none() {
                bad(at.clone(), "lists no packages".into());
            }
            let mut in_group = BTreeSet::new();
            for p in &g.headers {
                if !valid_package_name(p) {
                    bad(at.clone(), format!("invalid header package {p:?}"));
                }
            }
            for (p, _) in g.all_packages() {
                if !valid_package_name(p) {
                    bad(at.clone(), format!("invalid package name {p:?}"));
                }
                if !in_group.insert(p) {
                    bad(at.clone(), format!("{p} is listed twice"));
                }
            }
            check_platforms(&at, &g.platforms, &mut bad);
            for (p, ps) in &g.only {
                if !in_group.contains(p.as_str()) {
                    bad(
                        at.clone(),
                        format!("`only` names {p}, which the group does not list"),
                    );
                }
                check_platforms(&at, ps, &mut bad);
            }
        }
        for d in &self.desktops {
            let at = format!("desktop {}", d.id);
            for p in d.packages.iter().chain(&d.rot).chain(&d.aur) {
                if !valid_package_name(p) {
                    bad(at.clone(), format!("invalid package name {p:?}"));
                }
            }
            if d.display != Display::None && d.packages.is_empty() && d.rot.is_empty() {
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
                if excluded.contains(p) || !g.package_on(p, platform) {
                    continue;
                }
                match s {
                    Source::Aur => sel.aur.insert(p.to_string()),
                    _ => sel.repo.insert(p.to_string()),
                };
            }
        }
        let selected: Vec<&Group> = groups
            .iter()
            .filter(|id| !sel.skipped.contains_key(*id))
            .filter_map(|id| self.group(id))
            .collect();
        if selected.iter().any(|g| g.needs_headers) {
            for g in &selected {
                sel.repo
                    .extend(g.headers.iter().filter(|h| !excluded.contains(*h)).cloned());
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
                    .chain(&d.rot)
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
    fn repositories_per_platform() {
        let c = Catalog::parse(BUILTIN).unwrap();
        let ids = |p| {
            c.repositories_for(p)
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("apple-silicon")[0], "asahi-alarm");
        assert!(!ids("pc").contains(&"alarm".to_string()));
        // The Rot repository is not configured on installed systems until published.
        assert!(!ids("pc").contains(&"rot".to_string()));
        let alarm = c.repositories.iter().find(|r| r.id == "alarm").unwrap();
        assert!(
            alarm
                .pacman_conf()
                .contains("[core]\nServer = http://mirror.archlinuxarm.org/$arch/$repo")
        );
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
        for bad in ["", "-x", ".x", "a b", "a/b", "ü"] {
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
        let groups: Vec<String> = ["base", "kernel", "gaming", "asahi", "aur-helper"]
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
        let nv: Vec<String> = ["kernel", "kernel-lts", "nvidia-open"]
            .map(String::from)
            .to_vec();
        let s = c.resolve(&nv, None, &excl, "pc", false).unwrap();
        assert!(s.repo.contains("linux-headers") && s.repo.contains("linux-lts-headers"));
        let s = c.resolve(&nv[..2], None, &excl, "pc", false).unwrap();
        assert!(!s.repo.contains("linux-headers"));
        let cp = ["creative-production".to_string()];
        let arm = c.resolve(&cp, None, &excl, "arm64", false).unwrap();
        assert!(!arm.repo.contains("blender") && arm.repo.contains("kdenlive"));
    }
}
