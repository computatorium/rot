mod app;
mod config;
mod flatpak;
mod model;
mod work;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-software [VIEW] [--search TERM] [--preferences [KEY]]

Install, remove and update packages (pacman, AUR through paru).

  VIEW            Open this view: groups, search, installed, updates.
  --search TERM   Search the repositories for TERM.
  --preferences [KEY]  Open the preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.

Keys: Ctrl+1..4 views, Ctrl+F search or filter, F5 refresh, Ctrl+Q quit.
Configuration: ~/.config/rot/software.toml [keys] (see
/usr/share/rot/software.toml).";

fn main() {
    let mut view = None;
    let mut query: Option<String> = None;
    let mut pending_query = false;
    let argv = standard::argv(std::env::args_os().skip(1));
    for a in argv.text() {
        if std::mem::take(&mut pending_query) {
            query = Some(a.clone());
            continue;
        }
        match a.as_str() {
            "--search" => pending_query = true,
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
    if pending_query {
        eprintln!("rot-software: --search needs a term\n\n{USAGE}");
        std::process::exit(2);
    }
    if let Err(e) = run(view, query, argv.preferences) {
        eprintln!("rot-software: {e:#}");
        std::process::exit(1);
    }
}

fn run(
    view: Option<String>,
    query: Option<String>,
    preferences: Option<Option<String>>,
) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Software", "org.rot.Software", 1000, 680),
            app::Software::build(ui, loaded, component, view, query, preferences),
        )
    })?;
    Ok(())
}
