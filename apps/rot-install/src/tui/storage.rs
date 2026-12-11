use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::text::Line;
use rot_install::config::StorageChoice;
use rot_storage::Filesystem;

use super::App;
use super::widgets::{Field, SecretField, block, bold, checkbox, dim, field_line, text};
use crate::flow::storage::{self, FILESYSTEMS, Form, SWAPS};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Fs,
    Encrypt,
    Tpm,
    SecureBoot,
    Swap,
    Size,
    Pass,
    Pass2,
}

pub struct State {
    row: usize,
    form: Form,
    size: Field,
    pub pass: SecretField,
    pass2: SecretField,
    result: Result<storage::Preview, String>,
}

impl State {
    pub fn new() -> State {
        State {
            row: 0,
            form: Form::default(),
            size: Field::new("Space for Rot (GiB)", ""),
            pass: SecretField::new("Passphrase"),
            pass2: SecretField::new("Repeat passphrase"),
            result: Err(String::new()),
        }
    }
}

fn rows(app: &App) -> Vec<Row> {
    let firmware = app.env.facts.firmware;
    let mut v = vec![Row::Fs, Row::Encrypt];
    if app.storage.form.encrypt && firmware.tpm2 {
        v.push(Row::Tpm);
    }
    if firmware.setup_mode {
        v.push(Row::SecureBoot);
    }
    v.push(Row::Swap);
    if storage::takes_size(app.choice.as_ref()) {
        v.push(Row::Size);
    }
    if app.storage.form.encrypt {
        v.extend([Row::Pass, Row::Pass2]);
    }
    v
}

fn choice(app: &mut App) -> Result<StorageChoice, String> {
    app.storage.form.size = app.storage.size.value.clone();
    app.storage.form.choice(app.choice.as_ref())
}

fn recompute(app: &mut App) {
    let c = choice(app);
    app.storage.result = storage::preview(c, &app.ids, app.snap.as_ref(), &app.cfg.keymap);
}

pub fn enter(app: &mut App) {
    if let Some(c) = &app.choice {
        app.storage.form.adopt(c);
    }
    recompute(app);
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.storage;
    let rs = rows(app);
    let mut lines: Vec<Line> = rs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let focus = i == s.row;
            match r {
                Row::Fs => field_line(
                    "File system",
                    format!(
                        "‹ {} ›{}",
                        s.form.filesystem().id(),
                        if s.form.filesystem() == Filesystem::Btrfs {
                            "  with snapshots"
                        } else {
                            ""
                        }
                    ),
                    focus,
                ),
                Row::Encrypt => field_line(
                    "Encrypt this disk",
                    checkbox(s.form.encrypt).to_string(),
                    focus,
                ),
                Row::Tpm => field_line(
                    "Unlock with this computer's TPM",
                    checkbox(s.form.tpm2).to_string(),
                    focus,
                ),
                Row::SecureBoot => field_line(
                    "Set up Secure Boot",
                    checkbox(s.form.secure_boot).to_string(),
                    focus,
                ),
                Row::Swap => field_line("Swap", format!("‹ {} ›", s.form.swap().0), focus),
                Row::Size => {
                    let b = storage::bounds(app.choice.as_ref(), app.snap.as_ref());
                    let auto = b.map_or(String::new(), |b| format!(", {:.1}", b.auto));
                    let range = b.map_or(String::new(), |b| {
                        format!("  ({:.1} to {:.1} GiB)", b.min, b.max)
                    });
                    let shown = if s.size.value.is_empty() {
                        format!("automatic{auto}")
                    } else {
                        s.size.value.to_string()
                    };
                    field_line(s.size.label, format!("{shown}{range}"), focus)
                }
                Row::Pass => field_line(s.pass.label, "•".repeat(s.pass.value.len_chars()), focus),
                Row::Pass2 => {
                    field_line(s.pass2.label, "•".repeat(s.pass2.value.len_chars()), focus)
                }
            }
        })
        .collect();
    if s.form.encrypt && !app.keyboard.is_empty() {
        lines.push(Line::styled(app.keyboard.clone(), dim()));
    }
    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(3);
    let [top, bottom] =
        Layout::vertical([Constraint::Length(height), Constraint::Min(3)]).areas(area);
    f.render_widget(block("Encryption", true), top);
    text(f, top.inner(Margin::new(1, 1)), lines);
    f.render_widget(block("Summary", false), bottom);
    let plan_lines = match &s.result {
        Ok(v) => v.detail.iter().map(|l| Line::raw(l.clone())).collect(),
        Err(e) => vec![Line::styled(
            format!("This choice cannot be used: {e}"),
            bold(),
        )],
    };
    text(f, bottom.inner(Margin::new(1, 1)), plan_lines);
}

pub fn key(app: &mut App, k: KeyEvent) {
    let rs = rows(app);
    let Some(&row) = rs.get(app.storage.row).or(rs.last()) else {
        return;
    };
    let s = &mut app.storage;
    let cycle = |v: &mut usize, n: usize, back: bool| {
        *v = if back { (*v + n - 1) % n } else { (*v + 1) % n }
    };
    match (k.code, row) {
        (KeyCode::Esc, _) => return app.go(-1),
        (KeyCode::Up | KeyCode::BackTab, _) => s.row = s.row.saturating_sub(1),
        (KeyCode::Down | KeyCode::Tab, _) => s.row = (s.row + 1).min(rs.len() - 1),
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::Fs) => {
            cycle(&mut s.form.fs, FILESYSTEMS.len(), k.code == KeyCode::Left)
        }
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::Encrypt) => {
            s.form.encrypt = !s.form.encrypt
        }
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::Tpm) => {
            s.form.tpm2 = !s.form.tpm2
        }
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::SecureBoot) => {
            s.form.secure_boot = !s.form.secure_boot
        }
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::Swap) => {
            cycle(&mut s.form.swap, SWAPS.len(), k.code == KeyCode::Left)
        }
        (KeyCode::Enter, _) => {
            let c = match choice(app) {
                Ok(c) => c,
                Err(e) => return app.error = Some(e),
            };
            if let Err(e) = &app.storage.result {
                return app.error = Some(format!("This choice cannot be used: {e}"));
            }
            if c.encrypt
                && let Err(e) =
                    storage::check_passphrase(&app.storage.pass.value, &app.storage.pass2.value)
            {
                return app.error = Some(e);
            }
            app.cfg.security = app.storage.form.security(&app.env.facts.firmware);
            app.choice = Some(c);
            return app.go(1);
        }
        (_, Row::Size) => {
            s.size.key(&k);
        }
        (_, Row::Pass) => {
            s.pass.key(&k);
        }
        (_, Row::Pass2) => {
            s.pass2.key(&k);
        }
        _ => {}
    }
    app.error = None;
    recompute(app);
}
