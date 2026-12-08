//! Only explicit decisions are kept; everything else follows the catalog for the current desktop.

use std::collections::BTreeMap;

use crate::install::catalog::{Catalog, Desktop, Group};
use crate::install::origin::Origin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

impl Mode {
    pub fn id(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::Light => "light",
        }
    }
    pub fn other(self) -> Mode {
        match self {
            Mode::Dark => Mode::Light,
            Mode::Light => Mode::Dark,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub desktop: String,
    pub explicit: BTreeMap<String, bool>,
    pub theme: Option<String>,
    pub mode: Option<Mode>,
    /// Palette and accent of the `rot` theme when they differ from the defaults.
    pub palette: Option<String>,
    pub accent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupState {
    /// Supplied by the desktop itself (catalog `provides`).
    Native {
        programs: String,
    },
    Recommended,
    Detected {
        reason: String,
    },
    Optional,
    Explicit {
        on: bool,
    },
    ExplicitInapplicable {
        on: bool,
        reason: String,
    },
    NotApplicable {
        reason: String,
    },
}

#[derive(Clone, Debug)]
pub struct GroupView<'a> {
    pub group: &'a Group,
    pub state: GroupState,
    pub enabled: bool,
    pub default_on: bool,
}

impl GroupView<'_> {
    /// Why the group is on or off; `None` when it cannot be used here.
    pub fn origin(&self, desktop: &Desktop) -> Option<Origin> {
        let default = if self.default_on {
            "selected"
        } else {
            "not selected"
        };
        Some(match &self.state {
            GroupState::Native { programs } => {
                Origin::default(format!("{} includes {programs}", desktop.name))
            }
            GroupState::Recommended => Origin::default(format!(
                "selected for {} ({} preset)",
                desktop.name,
                desktop.preset.as_str()
            )),
            GroupState::Detected { reason } => Origin::detected(reason.clone()),
            GroupState::Optional => Origin::default("not selected by default"),
            GroupState::Explicit { on } if *on == self.default_on => {
                Origin::default(format!("{default} by default for {}", desktop.name))
            }
            GroupState::Explicit { .. } => Origin::Changed(format!(
                "you chose this; by default it is {default} for {}; d restores it",
                desktop.name
            )),
            GroupState::ExplicitInapplicable { on, reason } => Origin::Changed(format!(
                "you {} it, but {reason} It is not installed; d forgets the choice.",
                if *on { "selected" } else { "removed" }
            )),
            GroupState::NotApplicable { .. } => return None,
        })
    }

    pub fn unavailable(&self) -> Option<&str> {
        match &self.state {
            GroupState::NotApplicable { reason } => Some(reason),
            _ => None,
        }
    }

    /// Whether rot.json should record this group's state.
    pub fn written(&self) -> Option<bool> {
        match self.state {
            GroupState::Explicit { on } => Some(on),
            GroupState::Detected { .. } => Some(true),
            _ => None,
        }
    }

    pub fn toggleable(&self) -> bool {
        !matches!(
            self.state,
            GroupState::NotApplicable { .. } | GroupState::ExplicitInapplicable { .. }
        )
    }
}

fn applicability(group: &Group, desktop: &Desktop, system: &str) -> Option<String> {
    if !group.supports(system) {
        return Some(format!("it is not available on {system}."));
    }
    if group.graphical && !desktop.graphical() {
        return Some(format!(
            "it needs a graphical desktop and {} has none.",
            desktop.name
        ));
    }
    None
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

impl Selection {
    pub fn new(desktop: &str) -> Selection {
        Selection {
            desktop: desktop.to_string(),
            explicit: BTreeMap::new(),
            theme: None,
            mode: None,
            palette: None,
            accent: None,
        }
    }

    pub fn desktop<'a>(&self, catalog: &'a Catalog) -> &'a Desktop {
        catalog
            .desktop(&self.desktop)
            .unwrap_or(&catalog.desktops[0])
    }

    pub fn view<'a>(
        &self,
        catalog: &'a Catalog,
        system: &str,
        detected: &BTreeMap<&'static str, String>,
    ) -> Vec<GroupView<'a>> {
        let desktop = self.desktop(catalog);
        catalog
            .groups
            .iter()
            .map(|g| self.group_view(g, desktop, system, detected))
            .collect()
    }

    pub fn group_view<'a>(
        &self,
        group: &'a Group,
        desktop: &Desktop,
        system: &str,
        detected: &BTreeMap<&'static str, String>,
    ) -> GroupView<'a> {
        let inapplicable = applicability(group, desktop, system);
        let preset_default = group.defaults.for_preset(desktop.preset);
        let detected_reason = group
            .hardware
            .iter()
            .find_map(|k| detected.get(k.as_str()).cloned());
        let default_on = inapplicable.is_none() && (preset_default || detected_reason.is_some());
        let explicit = self.explicit.get(&group.id).copied();
        let (state, enabled) = match (inapplicable, explicit) {
            (Some(reason), Some(on)) => (GroupState::ExplicitInapplicable { on, reason }, false),
            (Some(reason), None) => (
                GroupState::NotApplicable {
                    reason: capitalize(&reason),
                },
                false,
            ),
            (None, Some(on)) => (GroupState::Explicit { on }, on),
            (None, None) => {
                if let Some(programs) = desktop.provides.get(&group.id) {
                    (
                        GroupState::Native {
                            programs: programs.clone(),
                        },
                        preset_default,
                    )
                } else if preset_default {
                    (GroupState::Recommended, true)
                } else if let Some(reason) = detected_reason {
                    (GroupState::Detected { reason }, true)
                } else {
                    (GroupState::Optional, false)
                }
            }
        };
        GroupView {
            group,
            state,
            enabled,
            default_on,
        }
    }

    pub fn toggle(&mut self, view: &GroupView<'_>) {
        if view.toggleable() {
            self.explicit.insert(view.group.id.clone(), !view.enabled);
        }
    }

    pub fn reset(&mut self, group: &str) {
        self.explicit.remove(group);
    }

    pub fn effective_theme(&self, catalog: &Catalog) -> String {
        let d = self.desktop(catalog);
        match &self.theme {
            Some(t) if catalog.theme_applicable(d, t) => t.clone(),
            _ => d.default_theme.clone(),
        }
    }

    pub fn effective_mode(&self) -> Mode {
        self.mode.unwrap_or(Mode::Dark)
    }

    pub fn conflicts(
        &self,
        catalog: &Catalog,
        system: &str,
        detected: &BTreeMap<&'static str, String>,
    ) -> Vec<String> {
        let desktop = self.desktop(catalog);
        let mut out: Vec<String> = self
            .view(catalog, system, detected)
            .into_iter()
            .filter_map(|v| match &v.state {
                GroupState::ExplicitInapplicable { on: true, reason } => Some(format!(
                    "{}: you selected it, but {reason} It will not be installed.",
                    v.group.name
                )),
                _ => None,
            })
            .collect();
        if let Some(t) = &self.theme
            && !catalog.theme_applicable(desktop, t)
        {
            let name = catalog.theme(t).map(|t| t.name.as_str()).unwrap_or(t);
            out.push(format!(
                "Theme: you chose {name}, which {} does not offer; {} is used instead.",
                desktop.name,
                catalog
                    .theme(&desktop.default_theme)
                    .map(|t| t.name.as_str())
                    .unwrap_or(&desktop.default_theme)
            ));
        }
        out
    }
}
