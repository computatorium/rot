//! Profile, desktop and groups by category. Hardware-recommended groups
//! are preselected with the reason; each package of a group can be
//! deselected in its detail view; AUR packages are only listed.

use std::collections::BTreeSet;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use rot_core::catalog::Source;
use rot_core::hardware::Detected;
use rot_install::config::{InstallConfig, NO_DESKTOP};

use super::App;
use super::widgets::{Menu, bold, checkbox, dim, text};
use crate::engine::Env;

#[derive(Clone, PartialEq, Eq)]
enum Row {
    Profile,
    Desktop,
    Multilib,
    Category(String),
    Group(String),
}

pub struct State {
    profiles: Vec<String>,
    profile: usize,
    /// `none` first, then the desktops available here.
    desktops: Vec<String>,
    desktop: usize,
    multilib: bool,
    chosen: BTreeSet<String>,
    excluded: BTreeSet<String>,
    recommended: BTreeSet<String>,
    notes: Vec<String>,
    menu: Menu,
    /// Group whose packages are shown, with its cursor.
    detail: Option<(String, Menu)>,
}

impl State {
    pub fn new(env: &Env, cfg: &InstallConfig, detected: &Detected) -> State {
        let c = &env.catalog;
        let p = &env.facts.platform;
        let rec = env.rules.recommend(detected, false);
        let mut s = State {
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
            menu: Menu::new(),
            detail: None,
        };
        s.profile = s
            .profiles
            .iter()
            .position(|p| *p == cfg.profile)
            .unwrap_or(0);
        s.reset(env);
        s
    }

    /// Defaults of the current profile plus the hardware recommendation.
    fn reset(&mut self, env: &Env) {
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

    fn profile_id(&self) -> Option<&String> {
        self.profiles.get(self.profile)
    }

    fn desktop_id(&self) -> Option<&String> {
        self.desktops.get(self.desktop)
    }

    fn rows(&self, env: &Env) -> Vec<Row> {
        let mut v = vec![Row::Profile, Row::Desktop];
        if env.facts.platform == "pc" {
            v.push(Row::Multilib);
        }
        for cat in &env.catalog.categories {
            let groups: Vec<Row> = env
                .catalog
                .groups
                .iter()
                .filter(|g| g.category == cat.id && g.available_on(&env.facts.platform))
                .map(|g| Row::Group(g.id.clone()))
                .collect();
            if !groups.is_empty() {
                v.push(Row::Category(cat.name.clone()));
                v.extend(groups);
            }
        }
        v
    }

    /// Write the choices into the configuration.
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
}

pub fn keys(app: &App) -> &'static str {
    if app.packages.detail.is_some() {
        "↑↓ choose · Space keep/leave out a package · Esc back to the groups"
    } else {
        "↑↓ choose · ←→ change · Space select group · Enter packages of a group · c continue · Esc back"
    }
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.packages;
    let env = &app.env;
    let mut cfg = app.cfg.clone();
    s.apply(env, &mut cfg);
    let count = env.selection(&cfg).map(|x| x.repo.len()).unwrap_or(0);
    let mut head = vec![Line::raw(format!(
        "{count} packages selected. Hardware: {}",
        if s.notes.is_empty() {
            "nothing specific detected".into()
        } else {
            s.notes.join("; ")
        }
    ))];
    if !s.recommended.is_empty() {
        head.push(Line::styled(
            format!(
                "Recommended for this hardware (preselected): {}",
                s.recommended.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
            dim(),
        ));
    }
    let [top, list] = Layout::vertical([
        Constraint::Length(head.len() as u16 + 1),
        Constraint::Min(3),
    ])
    .areas(area);
    text(f, top, head);

    if let Some((gid, menu)) = &s.detail {
        let Some(g) = env.catalog.group(gid) else {
            return;
        };
        let mut rows = vec![];
        for (p, src) in g.all_packages() {
            rows.push(match src {
                Source::Aur => Line::styled(
                    format!("    {p}  (AUR — not installed by the installer; use paru later)"),
                    dim(),
                ),
                _ if !g.package_on(p, &env.facts.platform) => {
                    Line::styled(format!("    {p}  (not built for this platform)"), dim())
                }
                _ if g.required => {
                    Line::styled(format!("{} {p}  ({src}, required)", checkbox(true)), dim())
                }
                _ => Line::raw(format!(
                    "{} {p}  ({src})",
                    checkbox(!s.excluded.contains(p))
                )),
            });
        }
        menu.render(
            f,
            list,
            &format!("{} — {}", g.name, g.description),
            true,
            rows,
        );
        return;
    }

    let rows = s
        .rows(env)
        .iter()
        .map(|r| match r {
            Row::Profile => {
                let p = s.profile_id().and_then(|id| env.catalog.profile(id));
                Line::raw(format!(
                    "Profile  ‹ {} ›  {}",
                    p.map_or("", |p| p.name.as_str()),
                    p.map_or("", |p| p.description.as_str())
                ))
            }
            Row::Desktop => Line::raw(format!(
                "Desktop  ‹ {} ›",
                s.desktop_id()
                    .and_then(|d| env.catalog.desktop(d))
                    .map_or("none", |d| d.name.as_str())
            )),
            Row::Multilib => Line::raw(format!(
                "{} 32-bit libraries (multilib; Steam, Wine)",
                checkbox(s.multilib)
            )),
            Row::Category(n) => Line::styled(n.clone(), bold()),
            Row::Group(id) => {
                // Rows are built from the catalog's groups; a missing one shows its id.
                let Some(g) = env.catalog.group(id) else {
                    return Line::raw(id.clone());
                };
                let mut t = format!(
                    "  {} {} — {}",
                    checkbox(s.chosen.contains(id) || g.required),
                    g.name,
                    g.description
                );
                if g.required {
                    t.push_str(" (required)");
                }
                if s.recommended.contains(id) {
                    t.push_str(" (recommended for this hardware)");
                }
                if g.requires_multilib && !s.multilib {
                    t.push_str(" (needs multilib)");
                }
                Line::raw(t)
            }
        })
        .collect();
    s.menu.render(f, list, "Software", true, rows);
}

pub fn key(app: &mut App, k: KeyEvent) {
    let env = app.env.clone();
    let s = &mut app.packages;
    if let Some((gid, menu)) = &mut s.detail {
        let Some(g) = env.catalog.group(gid) else {
            s.detail = None;
            return;
        };
        let pkgs: Vec<(String, bool)> = g
            .all_packages()
            .map(|(p, src)| {
                (
                    p.to_string(),
                    src != Source::Aur && g.package_on(p, &env.facts.platform) && !g.required,
                )
            })
            .collect();
        if menu.key(&k, pkgs.len(), |i| pkgs.get(i).is_some_and(|p| p.1)) {
            return;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Enter => s.detail = None,
            KeyCode::Char(' ') => {
                if let Some((p, true)) = pkgs.get(menu.cursor)
                    && !s.excluded.remove(p)
                {
                    if p == "sudo" && app.cfg.user.admin {
                        app.error = Some(
                            "sudo stays: the first user is an administrator and root is locked."
                                .into(),
                        );
                    } else {
                        s.excluded.insert(p.clone());
                    }
                }
            }
            _ => {}
        }
        return;
    }
    let rows = s.rows(&env);
    let ok = |i: usize| !matches!(rows.get(i), Some(Row::Category(_)) | None);
    if s.menu.key(&k, rows.len(), ok) {
        return;
    }
    let row = rows.get(s.menu.cursor).cloned();
    let back = k.code == KeyCode::Left;
    match (k.code, row) {
        (KeyCode::Esc, _) => app.go(-1),
        (KeyCode::Char('c'), _)
        | (KeyCode::Enter, Some(Row::Profile | Row::Desktop | Row::Multilib)) => {
            let mut cfg = app.cfg.clone();
            app.packages.apply(&env, &mut cfg);
            if let Err(e) = env.selection(&cfg) {
                app.error = Some(format!("{e:#}"));
                return;
            }
            app.cfg = cfg;
            app.go(1);
        }
        (KeyCode::Left | KeyCode::Right, Some(Row::Profile)) => {
            let n = s.profiles.len();
            s.profile = if back {
                (s.profile + n - 1) % n
            } else {
                (s.profile + 1) % n
            };
            s.reset(&env);
        }
        (KeyCode::Left | KeyCode::Right, Some(Row::Desktop)) => {
            let n = s.desktops.len();
            s.desktop = if back {
                (s.desktop + n - 1) % n
            } else {
                (s.desktop + 1) % n
            };
        }
        (KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right, Some(Row::Multilib)) => {
            s.multilib = !s.multilib
        }
        (KeyCode::Char(' '), Some(Row::Group(id))) => {
            if env.catalog.group(&id).is_some_and(|g| g.required) {
                app.error = Some("This group is required.".into());
            } else if !s.chosen.remove(&id) {
                s.chosen.insert(id);
            }
        }
        (KeyCode::Enter, Some(Row::Group(id))) => {
            let mut m = Menu::new();
            if let Some(g) = env.catalog.group(&id) {
                let n = g.all_packages().count();
                let pkgs: Vec<bool> = g
                    .all_packages()
                    .map(|(p, src)| {
                        src != Source::Aur && g.package_on(p, &env.facts.platform) && !g.required
                    })
                    .collect();
                m.settle(n, |i| pkgs.get(i).copied().unwrap_or(false));
            }
            s.detail = Some((id, m));
        }
        _ => {}
    }
}
