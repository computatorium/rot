use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Margin, Rect};
use ratatui::text::Line;
use rot_install::config::InstallConfig;

use super::App;
use super::widgets::{Field, SecretField, block, checkbox, dim, field_line, text};
use crate::flow::user;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Full,
    Name,
    Host,
    Pass,
    Pass2,
    Admin,
    Root,
    Root2,
    Updates,
}

pub struct State {
    row: usize,
    full: Field,
    name: Field,
    host: Field,
    pub pass: SecretField,
    pass2: SecretField,
    admin: bool,
    pub root: SecretField,
    root2: SecretField,
    updates: bool,
}

impl State {
    pub fn new(cfg: &InstallConfig) -> State {
        State {
            row: 0,
            full: Field::new("Full name", &cfg.user.full_name),
            name: Field::new("Username", &cfg.user.name),
            host: Field::new("Computer name", &cfg.hostname),
            pass: SecretField::new("Password"),
            pass2: SecretField::new("Repeat password"),
            admin: cfg.user.admin,
            root: SecretField::new("Administrator password"),
            root2: SecretField::new("Repeat administrator password"),
            updates: cfg.update_check,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut v = vec![
            Row::Full,
            Row::Name,
            Row::Host,
            Row::Pass,
            Row::Pass2,
            Row::Admin,
        ];
        if !self.admin {
            v.extend([Row::Root, Row::Root2]);
        }
        v.push(Row::Updates);
        v
    }
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.user;
    let dots = |x: &SecretField| "•".repeat(x.value.len_chars());
    let mut lines: Vec<Line> = s
        .rows()
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let focus = i == s.row;
            match r {
                Row::Full => field_line(s.full.label, s.full.value.clone(), focus),
                Row::Name => field_line(s.name.label, s.name.value.clone(), focus),
                Row::Host => field_line(s.host.label, s.host.value.clone(), focus),
                Row::Pass => field_line(s.pass.label, dots(&s.pass), focus),
                Row::Pass2 => field_line(s.pass2.label, dots(&s.pass2), focus),
                Row::Admin => field_line(
                    "Administrator",
                    format!("{}  make this account an administrator", checkbox(s.admin)),
                    focus,
                ),
                Row::Root => field_line(s.root.label, dots(&s.root), focus),
                Row::Root2 => field_line(s.root2.label, dots(&s.root2), focus),
                Row::Updates => field_line(
                    "Updates",
                    format!(
                        "{}  check automatically; never installs on its own",
                        checkbox(s.updates)
                    ),
                    focus,
                ),
            }
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "A username uses lowercase letters, digits, - and _, and starts with a letter.",
        dim(),
    ));
    if !app.keyboard.is_empty() {
        lines.push(Line::styled(app.keyboard.clone(), dim()));
    }
    f.render_widget(block("Your account", true), area);
    text(f, area.inner(Margin::new(1, 1)), lines);
}

fn check(s: &State) -> Result<(), String> {
    user::check(&user::Account {
        full_name: &s.full.value,
        name: &s.name.value,
        host: &s.host.value,
        pass: &s.pass.value,
        pass2: &s.pass2.value,
        admin: s.admin,
        root: &s.root.value,
        root2: &s.root2.value,
    })
}

pub fn key(app: &mut App, k: KeyEvent) {
    let s = &mut app.user;
    let rows = s.rows();
    let Some(&row) = rows.get(s.row).or(rows.last()) else {
        return;
    };
    match (k.code, row) {
        (KeyCode::Esc, _) => app.go(-1),
        (KeyCode::Up | KeyCode::BackTab, _) => s.row = s.row.saturating_sub(1),
        (KeyCode::Down | KeyCode::Tab, _) => s.row = (s.row + 1).min(rows.len() - 1),
        (KeyCode::Char(' '), Row::Admin) => s.admin = !s.admin,
        (KeyCode::Char(' '), Row::Updates) => s.updates = !s.updates,
        (KeyCode::Enter, _) => match check(s) {
            Ok(()) => {
                app.cfg.user.full_name = user::full_name(&s.full.value, &s.name.value);
                app.cfg.user.name = s.name.value.clone();
                app.cfg.user.admin = s.admin;
                app.cfg.hostname = s.host.value.clone();
                app.cfg.update_check = s.updates;
                app.go(1);
            }
            Err(e) => app.error = Some(e),
        },
        (_, Row::Full) => {
            s.full.key(&k);
        }
        (_, Row::Name) => {
            s.name.key(&k);
        }
        (_, Row::Host) => {
            s.host.key(&k);
        }
        (_, Row::Pass) => {
            s.pass.key(&k);
        }
        (_, Row::Pass2) => {
            s.pass2.key(&k);
        }
        (_, Row::Root) => {
            s.root.key(&k);
        }
        (_, Row::Root2) => {
            s.root2.key(&k);
        }
        _ => {}
    }
}
