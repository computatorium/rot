use std::collections::BTreeSet;

use rot_core::catalog::{Group, Source};
use rot_core::hardware::Detected;
use rot_install::config::{InstallConfig, NO_DESKTOP};

use crate::engine::Env;

pub fn packages(n: usize) -> String {
    rot_core::fmt::count(n, "package", "packages")
}

#[derive(Clone, PartialEq, Eq)]
pub enum Row {
    Profile,
    Desktop,
    Multilib,
    Category(String),
    Group(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Aur,
    Unsupported,
    Required,
    Optional,
}

pub struct Package {
    pub name: String,
    pub source: Source,
    pub kind: Kind,
}

impl Package {
    pub fn selectable(&self) -> bool {
        self.kind == Kind::Optional
    }
}

pub struct Model {
    pub profiles: Vec<String>,
    pub profile: usize,
    pub desktops: Vec<String>,
    pub desktop: usize,
    pub multilib: bool,
    pub chosen: BTreeSet<String>,
    pub excluded: BTreeSet<String>,
    pub recommended: BTreeSet<String>,
    pub notes: Vec<String>,
}

fn cycle(v: usize, n: usize, back: bool) -> usize {
    if n == 0 {
        0
    } else if back {
        (v + n - 1) % n
    } else {
        (v + 1) % n
    }
}

impl Model {
    pub fn new(env: &Env, cfg: &InstallConfig, detected: &Detected) -> Model {
        let c = &env.catalog;
        let p = env.facts.platform_id();
        let rec = env.rules.recommend(detected, false);
        let mut s = Model {
            profiles: c.profiles.iter().map(|p| p.id.clone()).collect(),
            profile: 0,
            desktops: std::iter::once(NO_DESKTOP.to_string())
                .chain(
                    c.desktops
                        .iter()
                        .filter(|d| d.available_on(p))
                        .map(|d| d.id.clone()),
                )
                .collect(),
            desktop: 0,
            multilib: false,
            chosen: BTreeSet::new(),
            excluded: BTreeSet::new(),
            recommended: rec
                .groups
                .into_iter()
                .filter(|g| c.group(g).is_some_and(|g| g.available_on(p)))
                .collect(),
            notes: rec.notes,
        };
        s.profile = s
            .profiles
            .iter()
            .position(|p| *p == cfg.profile)
            .unwrap_or(0);
        s.reset(env);
        s
    }

    pub fn reset(&mut self, env: &Env) {
        let Some(p) = self.profile_id().and_then(|id| env.catalog.profile(id)) else {
            return;
        };
        self.chosen = p.groups.iter().cloned().collect();
        self.chosen.extend(self.recommended.iter().cloned());
        self.excluded.clear();
        self.desktop = p
            .desktop
            .as_ref()
            .and_then(|d| self.desktops.iter().position(|x| x == d))
            .unwrap_or(0);
    }

    pub fn profile_id(&self) -> Option<&String> {
        self.profiles.get(self.profile)
    }

    pub fn desktop_id(&self) -> Option<&String> {
        self.desktops.get(self.desktop)
    }

    pub fn set_profile(&mut self, env: &Env, i: usize) {
        if i < self.profiles.len() && i != self.profile {
            self.profile = i;
            self.reset(env);
        }
    }

    pub fn cycle_profile(&mut self, env: &Env, back: bool) {
        let i = cycle(self.profile, self.profiles.len(), back);
        self.set_profile(env, i);
    }

    pub fn cycle_desktop(&mut self, back: bool) {
        self.desktop = cycle(self.desktop, self.desktops.len(), back);
    }

    pub fn rows(&self, env: &Env) -> Vec<Row> {
        let mut v = vec![Row::Profile, Row::Desktop];
        if env.facts.platform == Some(rot_core::boot::Platform::Pc) {
            v.push(Row::Multilib);
        }
        for cat in &env.catalog.categories {
            let groups: Vec<Row> = env
                .catalog
                .groups
                .iter()
                .filter(|g| g.category == cat.id && g.available_on(env.facts.platform_id()))
                .map(|g| Row::Group(g.id.clone()))
                .collect();
            if !groups.is_empty() {
                v.push(Row::Category(cat.name.clone()));
                v.extend(groups);
            }
        }
        v
    }

    pub fn apply(&self, env: &Env, cfg: &mut InstallConfig) {
        if let Some(profile) = self.profile_id() {
            cfg.profile = profile.clone();
        }
        let defaults: BTreeSet<String> = self
            .profile_id()
            .and_then(|id| env.catalog.profile(id))
            .map(|p| p.groups.iter().cloned().collect())
            .unwrap_or_default();
        cfg.add_groups = self.chosen.difference(&defaults).cloned().collect();
        cfg.remove_groups = defaults.difference(&self.chosen).cloned().collect();
        cfg.exclude_packages = self.excluded.clone();
        cfg.desktop = self.desktop_id().cloned();
        cfg.multilib = self.multilib;
    }

    pub fn is_on(&self, g: &Group) -> bool {
        g.required || self.chosen.contains(&g.id)
    }

    pub fn toggle_group(&mut self, env: &Env, id: &str) -> Result<(), String> {
        if env.catalog.group(id).is_some_and(|g| g.required) {
            return Err("This group is required.".into());
        }
        if !self.chosen.remove(id) {
            self.chosen.insert(id.to_string());
        }
        Ok(())
    }

    pub fn toggle_package(&mut self, name: &str, admin: bool) -> Result<(), String> {
        if self.excluded.remove(name) {
            return Ok(());
        }
        if name == "sudo" && admin {
            return Err(
                "sudo stays: the first user is an administrator and root is locked.".into(),
            );
        }
        self.excluded.insert(name.to_string());
        Ok(())
    }

    pub fn packages(&self, env: &Env, g: &Group) -> Vec<Package> {
        g.all_packages()
            .map(|(p, source)| {
                let kind = if source == Source::Aur {
                    Kind::Aur
                } else if !g.package_on(p, env.facts.platform_id()) {
                    Kind::Unsupported
                } else if g.required {
                    Kind::Required
                } else {
                    Kind::Optional
                };
                Package {
                    name: p.to_string(),
                    source,
                    kind,
                }
            })
            .collect()
    }

    pub fn count(&self, env: &Env, cfg: &InstallConfig) -> usize {
        let mut cfg = cfg.clone();
        self.apply(env, &mut cfg);
        env.selection(&cfg, None).map(|x| x.repo.len()).unwrap_or(0)
    }

    pub fn group_size(&self, env: &Env, g: &Group) -> usize {
        g.repo_packages()
            .filter(|p| g.package_on(p, env.facts.platform_id()) && !self.excluded.contains(*p))
            .count()
    }

    pub fn hardware(&self) -> String {
        if self.notes.is_empty() {
            "nothing specific detected".into()
        } else {
            self.notes.join("; ")
        }
    }

    pub fn validate(&self, env: &Env, cfg: &InstallConfig) -> Result<InstallConfig, String> {
        let mut cfg = cfg.clone();
        self.apply(env, &mut cfg);
        env.selection(&cfg, None).map_err(|e| format!("{e:#}"))?;
        Ok(cfg)
    }
}
