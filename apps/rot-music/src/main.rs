#![forbid(unsafe_code)]
mod app;
mod art;
mod cmd;
mod collect;
mod config;
mod field;
mod library;
mod menus;
mod models;
mod msg;
mod playlist;
mod plexlib;
mod query;
mod source;
mod view;

use anyhow::Result;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-music [--preferences [KEY]] [FILE|FOLDER|PLAYLIST]...

Music player and library manager.

  FILE|FOLDER|PLAYLIST  Play these.
  --preferences [KEY]   Open Preferences, at KEY if given.
  --version             Show the version.
  -h, --help            Show this help.";

fn main() {
    let argv = standard::argv(std::env::args_os().skip(1));
    let args = argv.text();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
        eprintln!("rot-music: unknown option {o:?}\n\n{USAGE}");
        std::process::exit(2);
    }
    if let Err(e) = run(args, argv.preferences) {
        eprintln!("rot-music: {e:#}");
        std::process::exit(1);
    }
}

fn run(startup: Vec<String>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Music", "org.rot.Music", WindowSize::Large),
            app::Music::build(ui, loaded, component, startup, preferences),
        )
    })?;
    Ok(())
}
