//! File system, encryption, swap and size for the chosen place; the plan is
//! recomputed on every change so refusals show at once.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::text::Line;
use rot_install::config::StorageChoice;
use rot_install::system::grub_luks_keymap_warning;
use rot_storage::units::{GIB, MIB};
use rot_storage::{Filesystem, Mode, Swap};

use super::App;
use super::widgets::{Field, SecretField, block, bold, checkbox, field_line, text};
use crate::engine::plan_choice;

const FS: [Filesystem; 3] = [Filesystem::Btrfs, Filesystem::Ext4, Filesystem::Xfs];
const SWAP: [(&str, Swap); 5] = [
    ("compressed RAM (zram)", Swap::Zram),
    ("none", Swap::None),
    ("4 GiB swap file", Swap::File { bytes: 4 * GIB }),
    ("8 GiB swap file", Swap::File { bytes: 8 * GIB }),
    ("16 GiB swap file", Swap::File { bytes: 16 * GIB }),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Fs,
    Encrypt,
    Swap,
    Size,
    Pass,
    Pass2,
}

pub struct State {
    row: usize,
    fs: usize,
    encrypt: bool,
    swap: usize,
    size: Field,
    pub pass: SecretField,
    pass2: SecretField,
    result: Result<Vec<String>, String>,
}

impl State {
    pub fn new() -> State {
        State {
            row: 0,
            fs: 0,
            encrypt: false,
            swap: 0,
            size: Field::new("Size for Rot (GiB)", ""),
            pass: SecretField::new("Passphrase"),
            pass2: SecretField::new("Passphrase again"),
            result: Ok(Vec::new()),
        }
    }
}

fn filesystem(s: &State) -> Filesystem {
    FS.get(s.fs).copied().unwrap_or_default()
}

fn swap(s: &State) -> (&'static str, Swap) {
    SWAP.get(s.swap).copied().unwrap_or(("none", Swap::None))
}

fn rows(app: &App) -> Vec<Row> {
    let mut v = vec![Row::Fs, Row::Encrypt, Row::Swap];
    if matches!(
        app.choice.as_ref().map(|c| &c.mode),
        Some(Mode::Alongside { .. } | Mode::AppleFree { .. })
    ) {
        v.push(Row::Size);
    }
    if app.storage.encrypt {
        v.extend([Row::Pass, Row::Pass2]);
    }
    v
}

fn choice(app: &App) -> Result<StorageChoice, String> {
    let s = &app.storage;
    let mut c = app.choice.clone().ok_or("no place chosen")?;
    c.filesystem = filesystem(s);
    c.encrypt = s.encrypt;
    c.swap = swap(s).1;
    c.size = match s.size.value.trim() {
        "" => None,
        v => {
            let g: f64 = v
                .parse()
                .map_err(|_| format!("{v:?} is not a size in GiB"))?;
            if !g.is_finite() || g <= 0.0 {
                return Err("the size must be positive".into());
            }
            Some(((g * GIB as f64) as u64) / MIB * MIB)
        }
    };
    Ok(c)
}

fn recompute(app: &mut App) {
    let r = match (choice(app), &app.snap) {
        (Ok(c), Some(snap)) => plan_choice(&c, &app.ids, snap).map(|p| {
            let mut lines = p.describe();
            lines.extend(grub_luks_keymap_warning(&p, &app.cfg.keymap));
            lines
        }),
        (Err(e), _) => Err(e),
        (_, None) => Err("the disks could not be read".into()),
    };
    app.storage.result = r;
}

pub fn enter(app: &mut App) {
    if let Some(c) = &app.choice {
        app.storage.fs = FS.iter().position(|f| *f == c.filesystem).unwrap_or(0);
    }
    recompute(app);
}

pub fn draw(app: &App, f: &mut Frame, area: Rect) {
    let s = &app.storage;
    let rs = rows(app);
    let lines: Vec<Line> = rs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let focus = i == s.row;
            match r {
                Row::Fs => field_line(
                    "File system",
                    format!(
                        "‹ {} ›{}",
                        filesystem(s).id(),
                        if filesystem(s) == Filesystem::Btrfs {
                            "  subvolumes, compression, snapshots"
                        } else {
                            ""
                        }
                    ),
                    focus,
                ),
                Row::Encrypt => {
                    field_line("Encrypt (LUKS2)", checkbox(s.encrypt).to_string(), focus)
                }
                Row::Swap => field_line("Swap", format!("‹ {} ›", swap(s).0), focus),
                Row::Size => field_line(
                    s.size.label,
                    if s.size.value.is_empty() && !focus {
                        "default".into()
                    } else {
                        s.size.value.clone()
                    },
                    focus,
                ),
                Row::Pass => field_line(s.pass.label, "•".repeat(s.pass.value.len_chars()), focus),
                Row::Pass2 => {
                    field_line(s.pass2.label, "•".repeat(s.pass2.value.len_chars()), focus)
                }
            }
        })
        .collect();
    let [top, bottom] =
        Layout::vertical([Constraint::Length(rs.len() as u16 + 2), Constraint::Min(3)]).areas(area);
    f.render_widget(block("Settings", true), top);
    text(f, top.inner(Margin::new(1, 1)), lines);
    f.render_widget(block("Plan", false), bottom);
    let plan_lines = match &s.result {
        Ok(v) => v.iter().map(|l| Line::raw(l.clone())).collect(),
        Err(e) => vec![Line::styled(format!("Not possible: {e}"), bold())],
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
            cycle(&mut s.fs, FS.len(), k.code == KeyCode::Left)
        }
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::Encrypt) => {
            s.encrypt = !s.encrypt
        }
        (KeyCode::Left | KeyCode::Right | KeyCode::Char(' '), Row::Swap) => {
            cycle(&mut s.swap, SWAP.len(), k.code == KeyCode::Left)
        }
        (KeyCode::Enter, _) => {
            let c = match choice(app) {
                Ok(c) => c,
                Err(e) => return app.error = Some(e),
            };
            if let Err(e) = &app.storage.result {
                return app.error = Some(format!("Not possible: {e}"));
            }
            if c.encrypt {
                let s = &app.storage;
                if s.pass.value.len_chars() < 8 {
                    return app.error = Some("Use a passphrase of at least 8 characters.".into());
                }
                if s.pass.value != s.pass2.value {
                    return app.error = Some("The two passphrases differ.".into());
                }
            }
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
