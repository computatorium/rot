//! Welcome and network status.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::widgets::{bold, dim, text};
use super::{App, Screen};

pub fn draw_welcome(app: &App, f: &mut Frame, area: Rect) {
    let mut l = vec![
        Line::styled("Rot — an Arch Linux derivative", bold()),
        Line::raw(""),
    ];
    if app.env.firstboot {
        l.push(Line::raw(
            "This configures the system you just started: software, language, keyboard, time zone and your user. No disk is changed.",
        ));
    } else {
        l.push(Line::raw(
            "This installs Rot: choose where, how the disk is set up, which software, your language and your user. Nothing is written before the review screen, where you confirm the exact plan.",
        ));
    }
    l.push(Line::raw(""));
    l.push(Line::raw(format!(
        "Platform: {}.  Log: {}",
        if app.env.facts.platform.is_empty() {
            "unknown"
        } else {
            &app.env.facts.platform
        },
        app.env.log_path.display()
    )));
    if let Some(e) = &app.snap_error {
        l.push(Line::raw(""));
        l.push(Line::styled(
            format!("The disks could not be read: {e}"),
            bold(),
        ));
    }
    if app.env.dry_run {
        l.push(Line::raw(""));
        l.push(Line::styled(
            "Dry run: the installation screen lists every step without running anything.",
            dim(),
        ));
    }
    text(f, area, l);
}

/// Interfaces that are up, and whether a default route exists.
fn network() -> (Vec<String>, bool) {
    let mut up = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let state = rot_sys::fsutil::read_capped(&e.path().join("operstate"), 1 << 20)
                .unwrap_or_default();
            if name != "lo" && state.trim() == "up" {
                up.push(name);
            }
        }
    }
    let route = rot_sys::fsutil::read_capped(std::path::Path::new("/proc/net/route"), 1 << 20)
        .map(|t| {
            t.lines()
                .skip(1)
                .any(|l| l.split_whitespace().nth(1) == Some("00000000"))
        })
        .unwrap_or(false);
    up.sort();
    (up, route)
}

pub fn draw_network(_app: &App, f: &mut Frame, area: Rect) {
    let (up, route) = network();
    let mut l = vec![];
    if route {
        l.push(Line::styled(
            format!("Connected ({}).", up.join(", ")),
            bold(),
        ));
        l.push(Line::raw(""));
        l.push(Line::raw("Packages are downloaded from the Arch mirrors."));
    } else {
        l.push(Line::styled("No network connection.", bold()));
        l.push(Line::raw(""));
        l.push(Line::raw(
            "The installer downloads packages. Wired networks connect by themselves. For Wi-Fi, quit (F10) and run `iwctl` (station wlan0 connect <name>) or `nmtui`, then start rot-install again; or switch to another console with Alt+F2.",
        ));
        l.push(Line::raw(""));
        l.push(Line::raw("Press r to check again."));
    }
    text(f, area, l);
}

pub fn key(app: &mut App, k: KeyEvent) {
    match k.code {
        KeyCode::Enter => app.go(1),
        KeyCode::Esc if app.screen == Screen::Network => app.go(-1),
        _ => {}
    }
}
