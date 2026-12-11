use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use super::App;
use super::widgets::{Field, block, bold, field_line};
use crate::engine::{Prepared, prepare};
use crate::flow::review::confirmed;

#[derive(Default)]
pub struct State {
    pub prepared: Option<Prepared>,
    pub lines: Vec<String>,
    problem: Option<String>,
    input: String,
    scroll: u16,
}

pub fn enter(app: &mut App) {
    let mut cfg = app.cfg.clone();
    cfg.storage = app.choice.clone();
    let r =
        prepare(&app.env, &cfg, app.snap.as_ref()).and_then(|p| p.review(&app.env).map(|l| (p, l)));
    let s = &mut app.review;
    s.input.clear();
    s.scroll = 0;
    match r {
        Ok((p, l)) => {
            s.prepared = Some(p);
            s.lines = l;
            s.problem = None;
        }
        Err(e) => {
            s.prepared = None;
            s.lines = Vec::new();
            s.problem = Some(format!("{e:#}"));
        }
    }
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.review;
    let [main, confirm] = Layout::vertical([Constraint::Min(5), Constraint::Length(3)]).areas(area);
    f.render_widget(block("Review", false), main);
    let lines: Vec<Line> = match &s.problem {
        Some(p) => vec![Line::styled(
            format!("Rot cannot be installed with these choices: {p}"),
            bold(),
        )],
        None => s
            .lines
            .iter()
            .map(|l| {
                if l.starts_with("ERASE")
                    || l.starts_with("CONFIRM")
                    || l.starts_with("  destroyed")
                {
                    Line::styled(l.clone(), bold())
                } else {
                    Line::raw(l.clone())
                }
            })
            .collect(),
    };
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((s.scroll, 0)),
        main.inner(Margin::new(1, 1)),
    );
    if let Some(p) = &s.prepared {
        let word = p.confirm_word();
        f.render_widget(
            block(&format!("Type “{word}” and press Enter"), true),
            confirm,
        );
        f.render_widget(
            field_line("Confirm", s.input.clone(), true),
            confirm.inner(Margin::new(1, 1)),
        );
    }
}

pub fn key(app: &mut App, k: KeyEvent) {
    let s = &mut app.review;
    match k.code {
        KeyCode::Esc => app.go(-1),
        KeyCode::Up => s.scroll = s.scroll.saturating_sub(1),
        KeyCode::Down => s.scroll = s.scroll.saturating_add(1),
        KeyCode::PageUp => s.scroll = s.scroll.saturating_sub(10),
        KeyCode::PageDown => s.scroll = s.scroll.saturating_add(10),
        KeyCode::Enter => match &s.prepared {
            Some(p) if confirmed(&s.input, p) => app.go(1),
            Some(p) => {
                app.error = Some(format!(
                    "Type “{}” exactly to start; nothing has been changed.",
                    p.confirm_word()
                ))
            }
            None => app.error = Some("Go back and change the choice named above.".into()),
        },
        _ => {
            let mut fld = Field::new("", &s.input);
            if fld.key(&k) {
                s.input = fld.value;
            }
        }
    }
}
