use std::sync::mpsc::TryRecvError;

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::text::Line;

use super::App;
use super::widgets::{Menu, block, bold, dim, text};
use crate::engine::Secrets;
use crate::flow::steps::{self, Run, Status, Steps};

#[derive(Default)]
pub struct State {
    run: Option<Run>,
    steps: Steps,
}

pub fn enter(app: &mut App) {
    let Some(p) = app.review.prepared.clone() else {
        app.progress.steps.done = Some(Err("nothing to install".into()));
        return;
    };
    let secrets = Secrets {
        user: app.user.pass.value.clone(),
        root: (!p.cfg.user.admin).then(|| app.user.root.value.clone()),
        luks: p
            .plan
            .as_ref()
            .is_some_and(|pl| pl.luks.is_some())
            .then(|| app.storage.pass.value.clone()),
    };
    app.progress = State {
        run: Some(steps::launch(app.env.clone(), p, secrets)),
        steps: Steps::default(),
    };
}

pub fn tick(app: &mut App) {
    let s = &mut app.progress;
    let Some(run) = &s.run else { return };
    loop {
        match run.rx.try_recv() {
            Ok(p) => s.steps.ingest(p),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                s.run = None;
                return;
            }
        }
        if s.steps.done.is_some() {
            s.run = None;
            return;
        }
    }
}

pub fn keys(app: &App) -> &'static str {
    if app.progress.steps.done.is_some() {
        "Enter quit"
    } else {
        "c cancel (stops the running command; the step's recovery note is shown)"
    }
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.progress.steps;
    let [list, out] =
        Layout::vertical([Constraint::Percentage(60), Constraint::Percentage(40)]).areas(area);
    let phase_w = s
        .rows
        .iter()
        .map(|r| rot_core::fmt::display_width(&r.phase))
        .max()
        .unwrap_or(0);
    let rows: Vec<Line> = s
        .rows
        .iter()
        .map(|r| {
            let mark = match r.status {
                Status::Planned => "   ",
                Status::Running => "[>]",
                Status::Ok => "[x]",
                Status::Failed => "[!]",
            };
            let l = format!("{mark} {:<phase_w$} {}", r.phase, r.label);
            match r.status {
                Status::Failed => Line::styled(l, bold()),
                Status::Planned | Status::Ok => Line::styled(l, dim()),
                Status::Running => Line::raw(l),
            }
        })
        .collect();
    let mut m = Menu::new();
    m.cursor = s.rows.len().saturating_sub(1);
    m.render(f, list, "Steps", s.done.is_none(), rows);

    let mut lines: Vec<Line> = Vec::new();
    match &s.done {
        Some(Ok(msg)) => lines.push(Line::styled(msg.clone(), bold())),
        Some(Err(e)) => {
            lines.push(Line::styled("The installation stopped.", bold()));
            for l in s.failure.as_deref().unwrap_or(e).lines() {
                lines.push(Line::raw(l.to_string()));
            }
        }
        None => {
            let h = out.height.saturating_sub(2) as usize;
            let skip = s.output.len().saturating_sub(h);
            lines.extend(s.output.iter().skip(skip).map(|l| Line::raw(l.clone())));
        }
    }
    f.render_widget(block("Output", false), out);
    text(f, out.inner(Margin::new(1, 1)), lines);
}

pub fn key(app: &mut App, k: KeyEvent, ctrl_c: bool) {
    let s = &mut app.progress;
    if s.steps.done.is_some() {
        if matches!(k.code, KeyCode::Enter | KeyCode::F(10) | KeyCode::Char('q')) || ctrl_c {
            app.quit = true;
        }
        return;
    }
    if k.code == KeyCode::Char('c') || ctrl_c {
        if let Some(r) = &s.run {
            r.cancel.cancel();
        }
        app.error = Some("Cancelling: the running command is being stopped…".into());
    }
}

pub fn final_message(app: &App) -> Option<String> {
    match &app.progress.steps.done {
        Some(Ok(m)) => Some(m.clone()),
        Some(Err(e)) => Some(format!(
            "rot-install stopped: {}",
            app.progress.steps.failure.as_deref().unwrap_or(e)
        )),
        None => None,
    }
}
