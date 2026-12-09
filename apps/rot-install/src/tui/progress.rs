//! Execution: a worker thread runs the phases; the JSON-lines log feeds
//! this progress list through a channel. Cancel stops the running command.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::text::Line;
use rot_sys::cancel::CancelToken;

use super::App;
use super::widgets::{Menu, block, bold, dim, text};
use crate::engine::{self, Progress, Secrets};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Planned,
    Running,
    Ok,
    Failed,
}

struct Row {
    phase: String,
    index: u64,
    label: String,
    status: Status,
}

#[derive(Default)]
pub struct State {
    rx: Option<Receiver<Progress>>,
    cancel: CancelToken,
    rows: Vec<Row>,
    output: VecDeque<String>,
    failure: Option<String>,
    done: Option<Result<String, String>>,
}

pub fn enter(app: &mut App) {
    let Some(p) = app.review.prepared.clone() else {
        app.progress.done = Some(Err("nothing to install".into()));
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
    let (tx, rx) = channel();
    let cancel = CancelToken::new();
    app.progress = State {
        rx: Some(rx),
        cancel: cancel.clone(),
        ..State::default()
    };
    let env = app.env.clone();
    let digest = p.digest.clone();
    std::thread::spawn(move || engine::run(&env, &p, &digest, secrets, cancel, tx));
}

pub fn tick(app: &mut App) {
    let s = &mut app.progress;
    let Some(rx) = &s.rx else { return };
    loop {
        match rx.try_recv() {
            Ok(Progress::Event(v)) => {
                let st = |k: &str| {
                    v.get(k)
                        .and_then(|x| x.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                let event = v.get("event").and_then(|x| x.as_str());
                let (phase, index) = (
                    st("phase"),
                    v.get("index").and_then(|x| x.as_u64()).unwrap_or(0),
                );
                let set = |rows: &mut Vec<Row>, status| {
                    if let Some(r) = rows
                        .iter_mut()
                        .rev()
                        .find(|r| r.phase == phase && r.index == index)
                    {
                        r.status = status;
                    }
                };
                match event {
                    Some("dry-run") | Some("step-start") => s.rows.push(Row {
                        phase: phase.clone(),
                        index,
                        label: st("label"),
                        status: if event == Some("dry-run") {
                            Status::Planned
                        } else {
                            Status::Running
                        },
                    }),
                    Some("step-ok") => set(&mut s.rows, Status::Ok),
                    Some("step-failed") => {
                        set(&mut s.rows, Status::Failed);
                        s.failure = Some(format!(
                            "{} failed: {}\n\nRecovery: {}",
                            st("label"),
                            st("detail"),
                            st("recovery")
                        ));
                    }
                    Some("refused") => s.failure = Some(st("reason")),
                    Some("output") => {
                        s.output.push_back(st("line"));
                        while s.output.len() > 200 {
                            s.output.pop_front();
                        }
                    }
                    _ => {}
                }
            }
            Ok(Progress::Finished(r)) => {
                s.done = Some(r);
                s.rx = None;
                return;
            }
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                s.rx = None;
                return;
            }
        }
    }
}

pub fn keys(app: &App) -> &'static str {
    if app.progress.done.is_some() {
        "Enter quit"
    } else {
        "c cancel (stops the running command; the step's recovery note is shown)"
    }
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.progress;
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
    if s.done.is_some() {
        if matches!(k.code, KeyCode::Enter | KeyCode::F(10) | KeyCode::Char('q')) || ctrl_c {
            app.quit = true;
        }
        return;
    }
    if k.code == KeyCode::Char('c') || ctrl_c {
        s.cancel.cancel();
        app.error = Some("Cancelling: the running command is being stopped…".into());
    }
}

/// Printed after the terminal is restored.
pub fn final_message(app: &App) -> Option<String> {
    match &app.progress.done {
        Some(Ok(m)) => Some(m.clone()),
        Some(Err(e)) => Some(format!(
            "rot-install stopped: {}",
            app.progress.failure.as_deref().unwrap_or(e)
        )),
        None => None,
    }
}

