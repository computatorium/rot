use super::App;
use super::widgets::{Menu, block, bold, dim, text};
use crate::flow::disk::{self, Entry};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;

pub struct State {
    opts: Vec<Entry>,
    menu: Menu,
}

impl Default for State {
    fn default() -> State {
        State {
            opts: Vec::new(),
            menu: Menu::new(),
        }
    }
}

pub fn enter(app: &mut App) {
    app.disk.opts = disk::entries(app.snap.as_ref(), app.snap_error.as_deref(), &app.ids);
    let ok = |i: usize| app.disk.opts.get(i).is_some_and(|o| o.choice.is_some());
    let n = app.disk.opts.len();
    app.disk.menu.settle(n, ok);
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let [list, detail] =
        Layout::vertical([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(area);
    let rows = app
        .disk
        .opts
        .iter()
        .map(|o| {
            if o.heading {
                Line::styled(o.label.clone(), bold())
            } else if o.choice.is_some() {
                Line::raw(format!("  {}", o.label))
            } else {
                Line::styled(format!("  {} — not possible", o.label), dim())
            }
        })
        .collect();
    app.disk.menu.render(f, list, "Choose", true, rows);
    let lines = app
        .disk
        .opts
        .get(app.disk.menu.cursor)
        .map(|o| o.detail.iter().map(|l| Line::raw(l.clone())).collect())
        .unwrap_or_default();
    f.render_widget(block("What happens", false), detail);
    text(f, detail.inner(ratatui::layout::Margin::new(1, 1)), lines);
}

pub fn key(app: &mut App, k: KeyEvent) {
    let n = app.disk.opts.len();
    let ok = |i: usize| app.disk.opts.get(i).is_some_and(|o| !o.heading);
    if app.disk.menu.key(&k, n, ok) {
        return;
    }
    match k.code {
        KeyCode::Esc => app.go(-1),
        KeyCode::Enter => match app.disk.opts.get(app.disk.menu.cursor) {
            Some(o) if o.choice.is_some() => {
                app.choice = o.choice.clone();
                app.go(1);
            }
            Some(o) => app.error = Some(o.refusal()),
            None => {}
        },
        _ => {}
    }
}
