//! Language, console keyboard and time zone: three searchable lists.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use rot_install::config::InstallConfig;

use super::App;
use super::widgets::Picker;
use crate::engine::Env;

pub struct State {
    focus: usize,
    pickers: [Picker; 3],
}

impl State {
    pub fn new(env: &Env, cfg: &InstallConfig) -> State {
        let f = &env.facts;
        State {
            focus: 0,
            pickers: [
                Picker::new(f.locales.iter().cloned(), &cfg.locale),
                Picker::new(f.keymaps.iter().cloned(), &cfg.keymap),
                Picker::new(f.timezones.iter().cloned(), &cfg.timezone),
            ],
        }
    }
}

const TITLES: [&str; 3] = ["Language", "Console keyboard", "Time zone"];

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let cols = Layout::horizontal([Constraint::Ratio(1, 3); 3]).split(area);
    for (i, ((p, col), title)) in app
        .locale
        .pickers
        .iter()
        .zip(cols.iter())
        .zip(TITLES)
        .enumerate()
    {
        p.render(f, *col, title, i == app.locale.focus);
    }
}

pub fn key(app: &mut App, k: KeyEvent) {
    let s = &mut app.locale;
    match k.code {
        KeyCode::Tab => s.focus = (s.focus + 1) % 3,
        KeyCode::BackTab => s.focus = (s.focus + 2) % 3,
        KeyCode::Esc => app.go(-1),
        KeyCode::Enter => {
            let pick = |i: usize| s.pickers.get(i)?.selected().map(str::to_string);
            match (pick(0), pick(1), pick(2)) {
                (Some(l), Some(k), Some(z)) => {
                    app.cfg.locale = l;
                    app.cfg.keymap = k;
                    app.cfg.timezone = z;
                    app.go(1);
                }
                _ => app.error = Some("Choose a language, a keyboard and a time zone.".into()),
            }
        }
        _ => {
            if let Some(p) = s.pickers.get_mut(s.focus) {
                p.key(&k);
            }
        }
    }
}
