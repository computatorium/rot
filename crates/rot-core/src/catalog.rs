use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;
pub const SYSTEM_PATH: &str = "/usr/share/rot/catalog.toml";

pub const BUILTIN: &str = include_str!("../../../arch/catalog.toml");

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

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub id: String,
    pub name: String,
    pub platforms: Vec<String>,

    pub servers: Vec<String>,

    pub keyring: String,

    #[serde(default)]
    pub first: bool,

    #[serde(default = "published_default")]
    pub published: bool,

    #[serde(default)]
    pub replaces_arch: Vec<String>,
}

fn published_default() -> bool {
    true
}

impl Repository {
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

    #[serde(default)]
    pub required: bool,

    #[serde(default)]
    pub essential: bool,

    #[serde(default)]
    pub removal_warning: Option<String>,

    #[serde(default)]
    pub packages: Vec<String>,

    #[serde(default)]
    pub rot: Vec<String>,

    #[serde(default)]
    pub external: Vec<String>,

    #[serde(default)]
    pub aur: Vec<String>,
    #[serde(default)]
    pub platforms: Vec<String>,

    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub needs_headers: bool,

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

    pub fn package_on(&self, package: &str, platform: &str) -> bool {
        self.only
            .get(package)
            .is_none_or(|ps| ps.iter().any(|p| p == platform))
    }

    pub fn all_packages(&self) -> impl Iterator<Item = (&str, Source)> {
        fn tag(v: &[String], s: Source) -> impl Iterator<Item = (&str, Source)> {
            v.iter().map(move |p| (p.as_str(), s))
        }
        tag(&self.packages, Source::Arch)
            .chain(tag(&self.rot, Source::Rot))
            .chain(tag(&self.external, Source::External))
            .chain(tag(&self.aur, Source::Aur))
    }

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

    pub fn system() -> Result<Catalog> {
        let p = Path::new(SYSTEM_PATH);
        if p.exists() {
            Catalog::load(p)
        } else {
            Catalog::parse(BUILTIN)
        }
    }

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
                if crate::boot::Platform::from_id(p).is_none() {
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
                    crate::boot::Platform::ALL
                        .map(crate::boot::Platform::id)
                        .to_vec()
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Selection {
    pub repo: BTreeSet<String>,
    pub aur: BTreeSet<String>,

    pub skipped: BTreeMap<String, String>,

    pub unavailable: BTreeMap<String, String>,
}

impl Selection {
    pub fn unavailable_note(&self) -> Option<String> {
        (!self.unavailable.is_empty()).then(|| {
            format!(
                "Not in the package repositories any more, so left out (renamed or dropped by Arch): {}.",
                self.unavailable
                    .iter()
                    .map(|(p, by)| format!("{p} ({by})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
    }
}

impl Catalog {
    pub fn resolve(
        &self,
        groups: &[String],
        desktop: Option<&str>,
        excluded: &BTreeSet<String>,
        platform: &str,
        multilib: bool,
        sync: Option<&crate::pacman::SyncDb>,
    ) -> Result<Selection> {
        let mut sel = Selection::default();
        let mut arch: BTreeMap<String, (String, bool)> = BTreeMap::new();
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
                    Source::Arch => arch
                        .insert(p.to_string(), (id.clone(), g.required || g.essential))
                        .is_none(),
                    Source::Rot | Source::External => sel.repo.insert(p.to_string()),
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
                for h in g.headers.iter().filter(|h| !excluded.contains(*h)) {
                    arch.insert(h.clone(), (g.id.clone(), true));
                }
            }
        }
        if let Some(d) = desktop {
            let d = self
                .desktop(d)
                .with_context(|| format!("unknown desktop {d:?}"))?;
            if !d.available_on(platform) {
                anyhow::bail!("{} is not available on {platform}", d.name);
            }
            for p in d.packages.iter().filter(|p| !excluded.contains(*p)) {
                arch.insert(p.clone(), (d.id.clone(), true));
            }
            sel.repo
                .extend(d.rot.iter().filter(|p| !excluded.contains(*p)).cloned());
            sel.aur
                .extend(d.aur.iter().filter(|p| !excluded.contains(*p)).cloned());
        }
        let mut missing = Vec::new();
        for (p, (by, essential)) in arch {
            if sel.repo.contains(&p) || sync.is_none_or(|db| db.resolves(&p)) {
                sel.repo.insert(p);
            } else if essential {
                missing.push(format!("{p} ({by})"));
            } else {
                sel.unavailable.insert(p, by);
            }
        }
        if !missing.is_empty() {
            anyhow::bail!(
                "the package repositories do not provide {}, which the system needs to start or to log in. Arch may have renamed or dropped them: update Rot's catalog, or check the mirrors and the repositories in pacman.conf",
                missing.join(", ")
            );
        }
        Ok(sel)
    }
}
