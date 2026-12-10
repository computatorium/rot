use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use rot_core::hardware::Detected;
use rot_install::config::InstallConfig;

use super::App;
use super::widgets::{Menu, bold, checkbox, dim, text};
use crate::engine::Env;
use crate::flow::packages::{Kind, Model, Row};

pub struct State {
    model: Model,
    menu: Menu,
    detail: Option<(String, Menu)>,
}

impl State {
    pub fn new(env: &Env, cfg: &InstallConfig, detected: &Detected) -> State {
        State {
            model: Model::new(env, cfg, detected),
            menu: Menu::new(),
            detail: None,
        }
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
    let m = &s.model;
    let env = &app.env;
    let count = m.count(env, &app.cfg);
    let mut head = vec![Line::raw(format!(
        "{} selected. Detected: {}",
        crate::flow::packages::packages(count),
        m.hardware()
    ))];
    if !m.recommended.is_empty() {
        head.push(Line::styled(
            format!(
                "Recommended for this computer (preselected): {}",
                m.recommended.iter().cloned().collect::<Vec<_>>().join(", ")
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
        let rows = m
            .packages(env, g)
            .into_iter()
            .map(|p| match p.kind {
                Kind::Aur => Line::styled(
                    format!(
                        "    {}  (AUR — not installed by the installer; use paru later)",
                        p.name
                    ),
                    dim(),
                ),
                Kind::Unsupported => Line::styled(
                    format!("    {}  (not available for this computer)", p.name),
                    dim(),
                ),
                Kind::Required => Line::styled(
                    format!("{} {}  ({}, required)", checkbox(true), p.name, p.source),
                    dim(),
                ),
                Kind::Optional => Line::raw(format!(
                    "{} {}  ({})",
                    checkbox(!m.excluded.contains(&p.name)),
                    p.name,
                    p.source
                )),
            })
            .collect();
        menu.render(
            f,
            list,
            &format!("{} — {}", g.name, g.description),
            true,
            rows,
        );
        return;
    }

    let rows = m
        .rows(env)
        .iter()
        .map(|r| match r {
            Row::Profile => {
                let p = m.profile_id().and_then(|id| env.catalog.profile(id));
                Line::raw(format!(
                    "Profile  ‹ {} ›  {}",
                    p.map_or("", |p| p.name.as_str()),
                    p.map_or("", |p| p.description.as_str())
                ))
            }
            Row::Desktop => Line::raw(format!(
                "Desktop  ‹ {} ›",
                m.desktop_id()
                    .and_then(|d| env.catalog.desktop(d))
                    .map_or("none", |d| d.name.as_str())
            )),
            Row::Multilib => Line::raw(format!(
                "{} 32-bit support, needed for Steam and Wine",
                checkbox(m.multilib)
            )),
            Row::Category(n) => Line::styled(n.clone(), bold()),
            Row::Group(id) => {
                let Some(g) = env.catalog.group(id) else {
                    return Line::raw(id.clone());
                };
                let mut t = format!("  {} {} — {}", checkbox(m.is_on(g)), g.name, g.description);
                if g.required {
                    t.push_str(" (required)");
                }
                if m.recommended.contains(id) {
                    t.push_str(" (recommended)");
                }
                if g.requires_multilib && !m.multilib {
                    t.push_str(" (needs 32-bit support)");
                }
                Line::raw(t)
            }
        })
        .collect();
    s.menu.render(f, list, "Software", true, rows);
}

pub fn key(app: &mut App, k: KeyEvent) {
    let env = app.env.clone();
    let admin = app.cfg.user.admin;
    let s = &mut app.packages;
    if let Some((gid, menu)) = &mut s.detail {
        let Some(g) = env.catalog.group(gid) else {
            s.detail = None;
            return;
        };
        let pkgs = s.model.packages(&env, g);
        if menu.key(&k, pkgs.len(), |i| {
            pkgs.get(i).is_some_and(|p| p.selectable())
        }) {
            return;
        }
        match k.code {
            KeyCode::Esc | KeyCode::Enter => s.detail = None,
            KeyCode::Char(' ') => {
                if let Some(p) = pkgs.get(menu.cursor).filter(|p| p.selectable())
                    && let Err(e) = s.model.toggle_package(&p.name, admin)
                {
                    app.error = Some(e);
                }
            }
            _ => {}
        }
        return;
    }
    let rows = s.model.rows(&env);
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
            match s.model.validate(&env, &app.cfg) {
                Ok(cfg) => {
                    app.cfg = cfg;
                    app.go(1);
                }
                Err(e) => app.error = Some(e),
            }
        }
        (KeyCode::Left | KeyCode::Right, Some(Row::Profile)) => s.model.cycle_profile(&env, back),
        (KeyCode::Left | KeyCode::Right, Some(Row::Desktop)) => s.model.cycle_desktop(back),
        (KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right, Some(Row::Multilib)) => {
            s.model.multilib = !s.model.multilib
        }
        (KeyCode::Char(' '), Some(Row::Group(id))) => {
            if let Err(e) = s.model.toggle_group(&env, &id) {
                app.error = Some(e);
            }
        }
        (KeyCode::Enter, Some(Row::Group(id))) => {
            let mut m = Menu::new();
            if let Some(g) = env.catalog.group(&id) {
                let pkgs = s.model.packages(&env, g);
                m.settle(pkgs.len(), |i| pkgs.get(i).is_some_and(|p| p.selectable()));
            }
            s.detail = Some((id, m));
        }
        _ => {}
    }
}
