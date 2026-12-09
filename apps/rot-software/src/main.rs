mod app;
mod config;
mod flatpak;
mod model;
mod work;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-software [VIEW] [--preferences [KEY]]

Install, remove and update packages (pacman, AUR through paru).

  VIEW            Open this view: groups, search, installed, updates.
  --preferences [KEY]  Open the preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.

Keys: Ctrl+1..4 views, Ctrl+F search or filter, F5 refresh, Ctrl+Q quit.
Configuration: ~/.config/rot/software.toml [keys] (see
/usr/share/rot/software.toml).";

fn main() {
    let mut view = None;
    let argv = standard::argv(std::env::args_os().skip(1));
    for a in argv.text() {
        match a.as_str() {
            "-V" | "--version" => {
                println!("rot-software {}", env!("CARGO_PKG_VERSION"));
                return;
            }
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
    if let Err(e) = run(view, argv.preferences) {
        eprintln!("rot-software: {e:#}");
        std::process::exit(1);
    }
}

fn run(view: Option<String>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Software", "org.rot.Software", 1000, 680),
            app::Software::build(ui, loaded, component, view, preferences),
        )
    })?;
    Ok(())
}
