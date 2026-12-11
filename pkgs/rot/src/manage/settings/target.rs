//! What validation knows about this system: the catalog, the palettes and
//! the generation that pending changes are measured against.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value};

use crate::common::fsutil;
use crate::common::release::ReleaseInfo;
use crate::install::catalog::{Catalog, Desktop, Group};

use super::super::Ctx;
use super::super::packages;
use super::super::palettes::Palettes;
use super::super::pkg;
use super::super::system::{self, SystemState};
use super::super::util::{current_system, note, warn};
use super::{CATALOG_JSON, Document, Key, SETTINGS_FILE, join_ids, parse_settings, show};

/// The catalog projection installed on every Rot system.
pub fn load_catalog() -> Result<Catalog> {
    let path = Path::new(CATALOG_JSON);
    let text = fsutil::read_opt(path)?.ok_or_else(|| {
        anyhow!(
            "{CATALOG_JSON} does not exist, so this system was built from a Rot release without \
             rot.json support\nhint: run `rot update` (or `rot apply` if the Rot input is \
             already current), then try again"
        )
    })?;
    let catalog: Catalog =
        serde_json::from_str(&text).with_context(|| format!("parsing {CATALOG_JSON}"))?;
    catalog
        .validate()
        .with_context(|| format!("invalid catalog {CATALOG_JSON}"))?;
    Ok(catalog)
}

/// The generation that is the default for the next boot and what it was
/// built from: the baseline that pending changes are measured against.
pub struct Baseline {
    pub generation: Option<u64>,
    /// Release metadata of the next-boot generation (else the active one).
    pub release: Option<ReleaseInfo>,
    /// Top-level directory of the generation `release` describes.
    pub root: Option<PathBuf>,
    /// rot.json as recorded in its host source: `None` when no source is
    /// recorded, `Some(None)` when the source has no rot.json.
    settings: Option<Option<Vec<u8>>>,
    /// Whether the next-boot generation is the running one.
    pub active: bool,
}

impl Baseline {
    pub fn read(ctx: &Ctx) -> Baseline {
        let state = SystemState::read().ok();
        let target = state.as_ref().and_then(|s| s.target.clone());
        let from_target = target
            .as_deref()
            .and_then(|t| ReleaseInfo::of_generation(t).ok());
        let root = if from_target.is_some() {
            target.clone()
        } else {
            Some(PathBuf::from("/run/current-system"))
        };
        let release = from_target.or_else(|| ctx.release.clone());
        let settings = target
            .as_deref()
            .and_then(system::host_source)
            .and_then(|src| fsutil::read_bytes_opt(&src.join(SETTINGS_FILE)).ok());
        Baseline {
            generation: state.as_ref().and_then(|s| s.target_id),
            release,
            root,
            settings,
            active: state
                .as_ref()
                .is_none_or(|s| s.target.is_some() && s.target == s.active),
        }
    }

    /// Whether the next-boot generation was built from exactly this file;
    /// `None` when that generation records no source.
    pub fn built_from(&self, doc: &Document) -> Option<bool> {
        self.settings
            .as_ref()
            .map(|s| s.as_deref() == doc.original.as_deref())
    }

    /// The explicit settings the next-boot generation was built from.
    pub fn built_document(&self) -> Option<Map<String, Value>> {
        match self.settings.as_ref()? {
            Some(bytes) => parse_settings(bytes).ok(),
            None => Some(Map::new()),
        }
    }

    /// Whether a group is enabled in the next-boot generation.
    pub(super) fn group_on(&self, id: &str) -> Option<bool> {
        let groups = self.release.as_ref()?.groups.as_ref()?;
        Some(groups.iter().any(|g| g == id))
    }
}

/// Everything validation and the listings need.
pub struct Target {
    pub catalog: Catalog,
    /// Nix system of the running system.
    pub system: String,
    /// Rot platform: `pc` or `apple-silicon`.
    pub platform: String,
    pub baseline: Baseline,
    /// /etc/rot/palettes.json; `None` on systems without it.
    pub palettes: Option<Palettes>,
}

/// Why a group is in its state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Explicit,
    Default,
    /// Not in rot.json, but the built system differs from the default.
    Nix,
    NotApplicable(String),
}

pub(super) struct GroupStatus<'c> {
    pub group: &'c Group,
    /// What the configuration asks for.
    pub on: bool,
    pub origin: Origin,
    /// Whether the next `rot apply` changes it.
    pub pending: bool,
}

impl Target {
    pub fn load(ctx: &Ctx) -> Result<Target> {
        let catalog = load_catalog()?;
        let system = current_system();
        let platform = ctx.release.as_ref().map_or_else(
            || {
                if system.starts_with("aarch64") {
                    "apple-silicon".to_string()
                } else {
                    "pc".to_string()
                }
            },
            |r| r.platform.clone(),
        );
        Ok(Target {
            catalog,
            system,
            platform,
            baseline: Baseline::read(ctx),
            palettes: Palettes::load().ok(),
        })
    }

    /// The desktop the configuration asks for: rot.json's, else the built
    /// system's when that did not come from its rot.json (a desktop set in
    /// a .nix file), else Sway.
    pub fn configured_desktop(&self, doc: &Document) -> &Desktop {
        doc.get(Key::Desktop.path())
            .and_then(Value::as_str)
            .and_then(|id| self.catalog.desktop(id))
            .or_else(|| {
                let from_settings = self
                    .baseline
                    .built_document()
                    .is_some_and(|m| m.contains_key("desktop"));
                if from_settings {
                    return None;
                }
                self.baseline
                    .release
                    .as_ref()
                    .and_then(|r| self.catalog.desktop(&r.desktop))
            })
            .or_else(|| self.catalog.desktop("sway"))
            .unwrap_or(&self.catalog.desktops[0])
    }

    /// Why a group cannot be used with `desktop` here, if it cannot.
    pub(super) fn applicability(&self, g: &Group, desktop: &Desktop) -> Option<String> {
        if !g.supports(&self.system) {
            return Some(format!("it is not available on {}", self.system));
        }
        if g.graphical && !desktop.graphical() {
            return Some(format!(
                "it needs a graphical desktop and {} has none",
                desktop.name
            ));
        }
        None
    }

    pub(super) fn default_on(&self, g: &Group, desktop: &Desktop) -> bool {
        self.applicability(g, desktop).is_none() && g.defaults.for_preset(desktop.preset)
    }

    pub(super) fn group_status<'c>(
        &'c self,
        doc: &Document,
        built: Option<&Map<String, Value>>,
        g: &'c Group,
    ) -> GroupStatus<'c> {
        let desktop = self.configured_desktop(doc);
        let explicit = doc
            .get(&["groups", g.id.as_str(), "enable"])
            .and_then(Value::as_bool);
        let default_on = self.default_on(g, desktop);
        let built_on = self.baseline.group_on(&g.id);
        let same_desktop = self
            .baseline
            .release
            .as_ref()
            .is_some_and(|r| r.desktop == desktop.id);
        let built_explicit = built.is_some_and(|m| {
            m.get("groups")
                .and_then(|gs| gs.get(&g.id))
                .and_then(|e| e.get("enable"))
                .is_some()
        });
        let (on, origin) = if let Some(reason) = self.applicability(g, desktop) {
            (false, Origin::NotApplicable(reason))
        } else if let Some(on) = explicit {
            (on, Origin::Explicit)
        } else {
            match built_on {
                Some(b) if same_desktop && b != default_on && !built_explicit => (b, Origin::Nix),
                _ => (default_on, Origin::Default),
            }
        };
        GroupStatus {
            group: g,
            on,
            origin,
            pending: built_on.is_some_and(|b| b != on),
        }
    }

    /// The problem with one setting's value, if any.
    pub(super) fn check_key(&self, key: Key, v: &Value, doc: &Document) -> Option<String> {
        if key.is_bool() {
            return (!v.is_boolean()).then(|| format!("expected true or false, not {v}"));
        }
        match key {
            Key::Desktop => {
                let available = || {
                    join_ids(
                        self.catalog
                            .desktops
                            .iter()
                            .filter(|d| d.supports(&self.system))
                            .map(|d| d.id.as_str()),
                    )
                };
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a desktop id, not {v}"));
                };
                match self.catalog.desktop(id) {
                    None => Some(format!(
                        "unknown desktop `{id}`; available: {}",
                        available()
                    )),
                    Some(d) if !d.supports(&self.system) => Some(format!(
                        "{} is not available on {}; available: {}",
                        d.name,
                        self.system,
                        available()
                    )),
                    Some(_) => None,
                }
            }
            Key::Theme => {
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a theme id, not {v}"));
                };
                let desktop = self.configured_desktop(doc);
                if self.catalog.theme_applicable(desktop, id) {
                    return None;
                }
                let offered = join_ids(
                    desktop
                        .themes
                        .iter()
                        .map(String::as_str)
                        .filter(|t| self.catalog.theme_applicable(desktop, t)),
                );
                Some(if self.catalog.theme(id).is_none() {
                    format!("unknown theme `{id}`; {} offers: {offered}", desktop.name)
                } else {
                    format!(
                        "{} does not offer `{id}`; it offers: {offered}",
                        desktop.name
                    )
                })
            }
            Key::Palette => {
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a palette id, not {v}"));
                };
                let p = self.palettes.as_ref()?;
                p.palette_problem(id).or_else(|| {
                    let mode = doc.get(Key::Mode.path()).and_then(Value::as_str)?;
                    p.mode_problem(id, mode)
                        .map(|m| format!("{m}; `rot theme set {id}` picks its mode"))
                })
            }
            Key::Accent => {
                let Some(a) = v.as_str() else {
                    return Some(format!("expected an accent, not {v}"));
                };
                self.palettes.as_ref()?.accent_problem(a)
            }
            Key::Mode => match v.as_str() {
                Some("dark" | "light") => None,
                _ => Some(format!("expected dark or light, not {}", show(v))),
            },
            Key::Font | Key::MonoFont | Key::SerifFont | Key::EmojiFont => {
                let role = key.font_role()?;
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a font id, not {v}"));
                };
                self.palettes
                    .as_ref()?
                    .fonts
                    .as_ref()?
                    .font_problem(role, id)
            }
            Key::FontSize => match v.as_u64() {
                Some(n) => self.palettes.as_ref()?.fonts.as_ref()?.size_problem(n),
                None => Some(format!("expected a whole number of points, not {v}")),
            },
            Key::FontCoverage => match v.as_str() {
                Some("auto" | "basic" | "full") => None,
                _ => Some(format!("expected auto, basic or full, not {}", show(v))),
            },
            Key::Machine => {
                let here = || {
                    join_ids(
                        self.catalog
                            .machines
                            .iter()
                            .filter(|m| m.platform == self.platform)
                            .map(|m| m.id.as_str()),
                    )
                };
                match v {
                    Value::Null => None,
                    Value::String(id) => match self.catalog.machine(id) {
                        None => Some(format!(
                            "unknown machine `{id}`; for {}: {}",
                            self.platform,
                            here()
                        )),
                        Some(m) if m.platform != self.platform => Some(format!(
                            "{} is a {} machine profile, this system is {}; for {}: {}",
                            m.name,
                            m.platform,
                            self.platform,
                            self.platform,
                            here()
                        )),
                        Some(_) => None,
                    },
                    other => Some(format!("expected a machine id, not {other}")),
                }
            }
            Key::Nvidia => match v.as_str() {
                Some("none") => None,
                Some("open" | "proprietary") if self.system == "x86_64-linux" => None,
                Some("open" | "proprietary") => Some(format!(
                    "NVIDIA drivers are only supported on x86_64-linux, not {}",
                    self.system
                )),
                _ => Some(format!(
                    "expected none, open or proprietary, not {}",
                    show(v)
                )),
            },
            Key::UpdateSchedule => match v.as_str() {
                Some("daily" | "weekly") => None,
                _ => Some(format!("expected daily or weekly, not {}", show(v))),
            },
            Key::Splash | Key::Laptop | Key::Updates => None,
        }
    }

    /// Every problem of a document, one line each (`key: problem`).
    pub fn problems(&self, doc: &Document) -> Vec<String> {
        let mut leaves: Vec<Vec<&str>> = Key::ALL.iter().map(|k| k.path().to_vec()).collect();
        leaves.push(vec![packages::SETTINGS_KEY]);
        leaves.push(pkg::SETTINGS_KEY.to_vec());
        leaves.push(pkg::REPOS_KEY.to_vec());
        leaves.extend(
            self.catalog
                .groups
                .iter()
                .map(|g| vec!["groups", g.id.as_str(), "enable"]),
        );
        let mut out = Vec::new();
        unknown_keys(&leaves, &[], &doc.root, &mut out);
        if doc.root.contains_key(packages::SETTINGS_KEY)
            && let Err(e) = packages::listed(doc)
        {
            out.push(format!("{}: {e:#}", packages::SETTINGS_KEY));
        }
        for key in Key::ALL {
            if let Some(v) = doc.get(key.path())
                && let Some(p) = self.check_key(key, v, doc)
            {
                out.push(format!("{}: {p}", key.dotted()));
            }
        }
        let desktop = self.configured_desktop(doc);
        for (id, value) in doc
            .root
            .get("groups")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let Some(g) = self.catalog.group(id) else {
                continue;
            };
            match value.get("enable") {
                None => {}
                Some(Value::Bool(true)) => {
                    if let Some(reason) = self.applicability(g, desktop) {
                        out.push(format!(
                            "groups.{id}.enable: {} does not apply here: {reason}",
                            g.name
                        ));
                    }
                }
                Some(Value::Bool(false)) => {}
                Some(other) => out.push(format!(
                    "groups.{id}.enable: expected true or false, not {other}"
                )),
            }
        }
        match pkg::foreign_lists(doc) {
            Err(e) => out.push(format!("foreign.packages: {e:#}")),
            Ok(lists) if lists.values().any(|l| !l.is_empty()) => {
                if let Some(g) = self.catalog.group("foreign-packages") {
                    let built = self.baseline.built_document();
                    if !self.group_status(doc, built.as_ref(), g).on {
                        out.push(
                            "foreign.packages: lists packages, but the foreign-packages group is \
                             off; `rot group enable foreign-packages` turns it on"
                                .to_string(),
                        );
                    }
                }
            }
            Ok(_) => {}
        }
        if let Err(e) = pkg::foreign_repos(doc) {
            out.push(format!("foreign.repos: {e:#}"));
        }
        out
    }

    /// After the desktop changed: drop explicit choices that no longer
    /// apply and report what changes.
    pub(super) fn adjust_for_desktop(&self, doc: &mut Document, old: &str) {
        let new = self.configured_desktop(doc).clone();
        if new.id == old {
            return;
        }
        let Some(old) = self.catalog.desktop(old).cloned() else {
            return;
        };
        if let Some(theme) = doc
            .get(Key::Theme.path())
            .and_then(Value::as_str)
            .map(str::to_string)
            && !self.catalog.theme_applicable(&new, &theme)
        {
            doc.remove(Key::Theme.path());
            note(format_args!(
                "dropped theme `{theme}`, which {} does not offer; it uses its default `{}`",
                new.name, new.default_theme
            ));
        }
        let explicit = doc.explicit_groups();
        let mut kept = Vec::new();
        for (id, on) in &explicit {
            let Some(g) = self.catalog.group(id) else {
                continue;
            };
            match self.applicability(g, &new) {
                Some(reason) => {
                    doc.remove(&["groups", id.as_str(), "enable"]);
                    note(format_args!(
                        "dropped your choice `{id}` {}, which does not apply to {}: {reason}; \
                         `rot group {} {id}` restores it on a desktop where it applies",
                        if *on { "on" } else { "off" },
                        new.name,
                        if *on { "enable" } else { "disable" }
                    ));
                }
                None => kept.push(format!("{id} {}", if *on { "on" } else { "off" })),
            }
        }
        if !kept.is_empty() {
            note(format_args!("kept your group choices: {}", kept.join(", ")));
        }
        let mut changes = Vec::new();
        for g in &self.catalog.groups {
            if explicit.iter().any(|(id, _)| id == &g.id) {
                continue;
            }
            let (before, after) = (self.default_on(g, &old), self.default_on(g, &new));
            if before != after {
                changes.push(format!("{}{}", if after { "+" } else { "-" }, g.id));
            }
        }
        if !changes.is_empty() {
            note(format_args!(
                "groups that follow the defaults change with {}: {}",
                new.name,
                changes.join(" ")
            ));
        }
    }
}

/// Keys of `map` (at `prefix`) that are neither one of the `leaves` nor an
/// object on the way to one, as modules/base/settings.nix refuses them.
fn unknown_keys(
    leaves: &[Vec<&str>],
    prefix: &[&str],
    map: &Map<String, Value>,
    out: &mut Vec<String>,
) {
    let children: BTreeSet<&str> = leaves
        .iter()
        .filter(|l| l.len() > prefix.len() && l.starts_with(prefix))
        .map(|l| l[prefix.len()])
        .collect();
    let parent = if prefix.is_empty() {
        SETTINGS_FILE.to_string()
    } else {
        prefix.join(".")
    };
    for (k, v) in map {
        if prefix.is_empty() && k == "$schema" && v.is_string() {
            continue;
        }
        let mut path = prefix.to_vec();
        path.push(k);
        let name = path.join(".");
        if !children.contains(k.as_str()) {
            out.push(if prefix == ["groups"] {
                format!("{name}: unknown group (`rot group list` shows them)")
            } else {
                format!(
                    "{name}: not a Rot setting; {parent} holds {}",
                    join_ids(children.iter().copied())
                )
            });
        } else if !leaves.contains(&path) {
            match v {
                Value::Object(m) => unknown_keys(leaves, &path, m, out),
                _ => out.push(format!("{name}: must be a JSON object")),
            }
        }
    }
}

/// After `rot edit rot`: warn about problems of the saved file, which the
/// build would otherwise refuse with an assertion.
pub fn report_problems(ctx: &Ctx, dir: &Path) {
    let problems = match Document::load(dir) {
        Err(e) => vec![format!("{e:#}")],
        Ok(doc) => match Target::load(ctx) {
            Ok(t) => t.problems(&doc),
            Err(e) => {
                warn(format_args!("{SETTINGS_FILE} was not checked: {e:#}"));
                return;
            }
        },
    };
    if !problems.is_empty() {
        warn(format_args!(
            "{} has problems that the build will refuse:\n  {}\nhint: run `rot edit rot` again \
             to fix them",
            dir.join(SETTINGS_FILE).display(),
            problems.join("\n  ")
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_keys_follow_the_leaves() {
        let leaves = vec![
            vec!["desktop"],
            vec!["appearance", "fonts", "size"],
            vec!["groups", "gaming", "enable"],
        ];
        let doc = json!({
            "$schema": "file:///etc/rot/rot.schema.json",
            "desktop": "sway",
            "appearance": { "fonts": { "size": 11, "colour": 1 } },
            "groups": { "gaming": { "enable": true, "extra": 1 }, "nope": {} },
            "hardware": 1,
        });
        let mut out = Vec::new();
        unknown_keys(&leaves, &[], doc.as_object().unwrap(), &mut out);
        assert_eq!(
            out,
            [
                "appearance.fonts.colour: not a Rot setting; appearance.fonts holds size",
                "groups.gaming.extra: not a Rot setting; groups.gaming holds enable",
                "groups.nope: unknown group (`rot group list` shows them)",
                "hardware: not a Rot setting; rot.json holds appearance, desktop, groups",
            ]
        );
    }
}
