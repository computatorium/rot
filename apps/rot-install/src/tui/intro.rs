use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::App;
use super::widgets::{bold, dim, text};
use crate::flow::{self, Screen};

pub fn draw_welcome(app: &App, f: &mut Frame, area: Rect) {
    let mut l = vec![
        Line::styled(Screen::Welcome.title(), bold()),
        Line::raw(""),
        Line::raw(if app.env.firstboot {
            "Press Enter to set up this system."
        } else {
            "Press Enter to begin the installation."
        }),
    ];
    if app.snap_error.is_some() {
        l.push(Line::raw(""));
        l.push(Line::styled(
            format!(
                "The disks could not be read. Details are saved in {}.",
                app.env.log_path.display()
            ),
            bold(),
        ));
    }
    if app.env.dry_run {
        l.push(Line::raw(""));
        l.push(Line::styled("Dry run: nothing will be changed.", dim()));
    }
    text(f, area, l);
}

pub fn draw_network(_app: &App, f: &mut Frame, area: Rect) {
    let flow::network::Status { route, .. } = flow::network::status();
    let mut l = vec![];
    if route {
        l.push(Line::styled("Connected.", bold()));
        l.push(Line::raw(""));
        l.push(Line::raw(
            "Rot will download its software over this connection.",
        ));
    } else {
        l.push(Line::styled("Not connected.", bold()));
        l.push(Line::raw(""));
        l.push(Line::raw(
            "Rot downloads its software while it installs. Wired networks connect by themselves. For Wi-Fi, quit with F10, run nmtui to join a network, then start the installer again.",
        ));
        l.push(Line::raw(""));
        l.push(Line::raw(
            "Press Enter to continue or restart the installer after connecting.",
        ));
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
