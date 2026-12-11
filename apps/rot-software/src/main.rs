#![forbid(unsafe_code)]
mod app;
mod cmd;
mod config;
mod firmware;
mod flatpak;
mod model;
mod work;

use anyhow::Result;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-software [VIEW] [--search TERM] [--preferences [KEY]]

Install, remove and update packages (pacman, AUR through paru).

  VIEW            Open this view: groups, search, installed, updates.
  --search TERM   Search the repositories for TERM.
  appstream:ID    Search for the application with this AppStream id.
  --preferences [KEY]  Open the preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.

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
            v if app::View::parse(v).is_some() && view.is_none() => view = Some(v.to_string()),
            v if v.starts_with("appstream:") => {
                query = Some(
                    v.trim_start_matches("appstream:")
                        .trim_start_matches('/')
                        .to_string(),
                );
            }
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
            WindowSpec::sized(ui, "Software", "org.rot.Software", WindowSize::Standard),
            app::Software::build(ui, loaded, component, view, query, preferences),
        )
    })?;
    Ok(())
}
