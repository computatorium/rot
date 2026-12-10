use super::App;
use super::widgets::{Menu, block, dim, text};
use crate::flow::Screen;
use crate::flow::disk::Group;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;

pub struct State {
    menu: Menu,
}

impl Default for State {
    fn default() -> State {
        State { menu: Menu::new() }
    }
}

pub fn enter(app: &mut App) {
    match app.screen {
        Screen::Kind => {
            app.disk.menu.cursor = app.picks.kind.unwrap_or(0);
            let n = app.picks.groups.len();
            let groups = &app.picks.groups;
            app.disk
                .menu
                .settle(n, |i| groups.get(i).is_some_and(Group::enabled));
        }
        _ => app.disk.menu.cursor = app.picks.disk.unwrap_or(0),
    }
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let [list, detail] =
        Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(area);
    let (title, rows, lines): (&str, Vec<Line>, Vec<Line>) = if app.screen == Screen::Kind {
        let rows = app
            .picks
            .groups
            .iter()
            .map(|g| {
                if g.enabled() {
                    Line::raw(g.row())
                } else {
                    Line::styled(g.row(), dim())
                }
            })
            .collect();
        let lines = app
            .picks
            .groups
            .get(app.disk.menu.cursor)
            .map(|g| vec![Line::raw(g.note())])
            .unwrap_or_default();
        ("Installation type", rows, lines)
    } else {
        let targets = app.picks.group().map(|g| g.targets.as_slice());
        let rows = targets
            .unwrap_or_default()
            .iter()
            .map(|t| Line::raw(t.row()))
            .collect();
        let lines = targets
            .and_then(|t| t.get(app.disk.menu.cursor))
            .map(|t| {
                let mut v: Vec<Line> = t.lines().into_iter().map(Line::raw).collect();
                v.push(Line::raw(""));
                v.push(Line::styled(t.path.clone(), dim()));
                v
            })
            .unwrap_or_default();
        ("Disk", rows, lines)
    };
    app.disk.menu.render(f, list, title, true, rows);
    f.render_widget(block("Summary", false), detail);
    text(f, detail.inner(ratatui::layout::Margin::new(1, 1)), lines);
}

pub fn key(app: &mut App, k: KeyEvent) {
    let kind = app.screen == Screen::Kind;
    let n = if kind {
        app.picks.groups.len()
    } else {
        app.picks.group().map_or(0, |g| g.targets.len())
    };
    let groups = &app.picks.groups;
    let ok = |i: usize| !kind || groups.get(i).is_some_and(Group::enabled);
    if app.disk.menu.key(&k, n, ok) {
        return;
    }
    match k.code {
        KeyCode::Esc => app.go(-1),
        KeyCode::Enter if kind => {
            app.picks.pick_kind(Some(app.disk.menu.cursor));
            if app.picks.group().is_some() {
                app.go(1);
            }
        }
        KeyCode::Enter => {
            app.picks.pick_disk(app.disk.menu.cursor);
            match app.picks.target().map(|t| t.choice.clone()) {
                Some(c) => {
                    app.choice = Some(c);
                    app.go(1);
                }
                None => app.error = Some("Choose a disk.".into()),
            }
        }
        _ => {}
    }
}
