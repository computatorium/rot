//! Rot Settings: system-wide settings, organized by category with search.
//!
//! Application preferences live in each application (Ctrl+,); everything
//! system-wide lives here (see "Settings placement" in docs/ARCHITECTURE.md).

mod app;
mod backends;
mod config;
mod debounce;
mod dialogs;
mod live;
mod model;
mod pages;
mod store;
mod sys;

use anyhow::Result;
use rot_ui::{Ui, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-settings [PAGE]

System-wide settings: appearance, displays, sound, network, bluetooth, power,
windows, keyboard, default applications, users, login, updates, about.

  PAGE            Open this page: appearance, displays, sound, network, bluetooth,
                  power, windows, keyboard, default-applications, users, login, updates,
                  about.
  -h, --help      Show this help.

Keys: Ctrl+F search, Alt+Up/Down previous/next category, F1 help, Ctrl+Q quit.
Configuration: ~/.config/rot/settings.toml [keys] (see
/usr/share/rot/settings.toml).";

fn main() {
    let mut page = None;
    for a in std::env::args().skip(1) {
        match a.as_str() {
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
    if let Err(e) = run(page.as_deref()) {
        eprintln!("rot-settings: {e:#}");
        std::process::exit(1);
    }
}

fn run(page: Option<&str>) -> Result<()> {
    let env = store::Env::system()?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let mut ui = Ui::new(&tokens);
    let app = app::Settings::build(&mut ui, env, page)?;
    rot_ui::check_display()?;
    rot_ui::run(
        WindowSpec::toplevel("Settings", "org.rot.Settings", 960, 640),
        ui,
        app,
    )?;
    Ok(())
}
