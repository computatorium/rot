//! Rot Software: install, remove and update packages.
//!
//! pacman stays authoritative: queries and previews run unprivileged,
//! every change shows its exact preview first and then runs through
//! pkexec (polkit) as one pacman transaction. Updates are always a full
//! `-Syu`; AUR packages go through paru in a terminal for PKGBUILD review.

// ROT-GAP(software-flatpak): no Flatpak views; pacman and AUR only.
// ROT-GAP(software-aur-search): AUR packages are reachable through catalog
// groups only, not by search.
// ROT-GAP(software-ratings): no screenshots, ratings or AppStream data.
mod app;
mod config;
mod model;
mod work;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-software [VIEW]

Install, remove and update packages (pacman, AUR through paru).

  VIEW            Open this view: groups, search, installed, updates.
  -h, --help      Show this help.

Keys: Ctrl+1..4 views, Ctrl+F search or filter, F5 refresh, Ctrl+Q quit.
Configuration: ~/.config/rot/software.toml [keys] (see
/usr/share/rot/software.toml).";

fn main() {
    let mut view = None;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            v if app::VIEWS.contains(&v) && view.is_none() => view = Some(v.to_string()),
            o => {
                eprintln!("rot-software: unknown argument {o:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = run(view) {
        eprintln!("rot-software: {e:#}");
        std::process::exit(1);
    }
}

fn run(view: Option<String>) -> Result<()> {
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let mut ui = Ui::new(&tokens);
    let app = app::Software::build(&mut ui, view.as_deref());
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Software", "org.rot.Software", 1000, 680),
        ui,
        app,
    )?;
    Ok(())
}
