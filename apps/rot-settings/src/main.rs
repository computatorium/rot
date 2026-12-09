mod app;
mod backends;
mod bindings;
mod config;
mod debounce;
mod dialogs;
mod live;
mod model;
mod pages;
mod schemas;
mod store;
mod sys;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-settings [PAGE] [--preferences [KEY]]

System-wide settings: appearance, displays, sound, network, bluetooth, power,
windows, keyboard, mouse, default applications, users, login, updates, about,
and one page for every installed component's configuration (clock, launch, ...).

  PAGE            Open this page: appearance, displays, sound, network, bluetooth,
                  power, windows, keyboard, mouse, default-applications, users,
                  login, updates, about, or a component name such as clock.
  --preferences [KEY]  Open Settings' own preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.

Keys: Ctrl+F search, Alt+Up/Down previous/next category, F1 help, Ctrl+Q quit.
Configuration: ~/.config/rot/settings.toml [keys] (see
/usr/share/rot/settings.toml).";

fn main() {
    let mut page = None;
    let argv = standard::argv(std::env::args_os().skip(1));
    for a in argv.text() {
        match a.as_str() {
            "-V" | "--version" => {
                println!("rot-settings {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            p if !p.starts_with('-') && page.is_none() => page = Some(p.to_string()),
            o => {
                eprintln!("rot-settings: unknown argument {o:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = run(page, argv.preferences) {
        eprintln!("rot-settings: {e:#}");
        std::process::exit(1);
    }
}

fn run(page: Option<String>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    let env = store::Env::system()?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Settings", "org.rot.Settings", 960, 640),
            app::Settings::build(ui, loaded, component, env, page, preferences),
        )
    })?;
    Ok(())
}
