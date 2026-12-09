//! Where to install: every mode rot-storage offers on this machine, each
//! already planned with the defaults so refusals show inline.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use rot_core::fmt;
use rot_install::config::StorageChoice;
use rot_storage::inspect::system_partition;
use rot_storage::{EspChoice, Mode, alongside};
use rot_sys::hw::system::Platform;

use super::App;
use super::widgets::{Menu, block, bold, dim, text};
use crate::engine::plan_choice;

struct Opt {
    label: String,
    heading: bool,
    /// The plan summary, or why this option is refused.
    detail: Vec<String>,
    choice: Option<StorageChoice>,
}

pub struct State {
    opts: Vec<Opt>,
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

fn heading(t: &str) -> Opt {
    Opt {
        label: t.into(),
        heading: true,
        detail: Vec::new(),
        choice: None,
    }
}

pub fn enter(app: &mut App) {
    let mut opts = Vec::new();
    let Some(snap) = &app.snap else {
        opts.push(Opt {
            label: "The disks could not be read".into(),
            heading: false,
            detail: vec![app.snap_error.clone().unwrap_or_default()],
            choice: None,
        });
        app.disk.opts = opts;
        return;
    };
    let planned = |label: String, choice: StorageChoice| match plan_choice(&choice, &app.ids, snap)
    {
        Ok(p) => Opt {
            label,
            heading: false,
            detail: p.describe(),
            choice: Some(choice),
        },
        Err(e) => Opt {
            label,
            heading: false,
            detail: vec![e],
            choice: None,
        },
    };
    if snap.platform == Platform::AppleSilicon {
        opts.push(heading("Space prepared by the Asahi installer"));
        for d in &snap.storage.disks {
            match rot_storage::plan::apple_regions(d) {
                Ok(rs) => {
                    for r in rs {
                        opts.push(planned(
                            format!(
                                "{} free on {}",
                                fmt::bytes(r.sectors() * d.log_sec()),
                                d.dev.path
                            ),
                            StorageChoice::new(Mode::AppleFree {
                                region_start: Some(r.start),
                            }),
                        ));
                    }
                }
                Err(e) => opts.push(Opt {
                    label: d.identity_line(),
                    heading: false,
                    detail: vec![e.to_string()],
                    choice: None,
                }),
            }
        }
    } else {
        opts.push(heading("Erase a whole disk"));
        for d in &snap.storage.disks {
            opts.push(planned(
                format!("Erase {}", d.identity_line()),
                StorageChoice::new(Mode::Erase {
                    disk: d.stable_id(),
                }),
            ));
        }
        let sp = alongside::spaces(snap);
        opts.push(heading("Next to the existing systems"));
        for s in &sp.spaces {
            opts.push(planned(
                format!("{} on {}, up to {}", s.reason, s.disk, fmt::bytes(s.max)),
                StorageChoice::new(Mode::Alongside {
                    disk: s.disk_id.clone(),
                    target: s.target.clone(),
                }),
            ));
        }
        for u in &sp.unusable {
            opts.push(Opt {
                label: u.what.clone(),
                heading: false,
                detail: vec![u.why.to_string()],
                choice: None,
            });
        }
        opts.push(heading(
            "Prepared partitions (root is formatted, the ESP is reused)",
        ));
        let parts: Vec<_> = snap.storage.disks.iter().flat_map(|d| &d.parts).collect();
        for esp in parts.iter().filter(|p| p.is_esp_type()) {
            for root in parts
                .iter()
                .filter(|p| !p.is_esp_type() && !system_partition(p))
            {
                let (Some(ru), Some(eu)) = (&root.partuuid, &esp.partuuid) else {
                    continue;
                };
                let mut c = StorageChoice::new(Mode::Manual { root: ru.clone() });
                c.esp = EspChoice::Reuse {
                    partuuid: eu.clone(),
                };
                opts.push(planned(
                    format!("Root {} · ESP {}", root.describe(), esp.path),
                    c,
                ));
            }
        }
    }
    app.disk.opts = opts;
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
            Some(o) => {
                app.error = Some(format!(
                    "Not possible: {}",
                    o.detail.first().cloned().unwrap_or_default()
                ))
            }
            None => {}
        },
        _ => {}
    }
}
