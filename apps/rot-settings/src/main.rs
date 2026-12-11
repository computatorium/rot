#![forbid(unsafe_code)]
mod app;
mod arrange;
mod backends;
mod bindings;
mod cmd;
mod config;
mod debounce;
mod dialogs;
mod grants;
mod host;
mod live;
mod model;
mod netforms;
mod pages;
mod programs;
mod schemas;
mod sys;

use anyhow::Result;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-settings [PAGE] [--join SSID] [--preferences [KEY]]

System-wide settings in sections: connectivity (network, bluetooth), device
(displays, sound, power, keyboard, mouse, printers), personal (appearance,
desktop, notifications, wallpaper, accessibility), accounts and security (users,
privacy), system (datetime, region, updates, backup, default-applications,
about) and applications, with one page for every installed component's
configuration (clock, launch, ...).

  PAGE            Open this page: network, bluetooth, displays, sound, power,
                  keyboard, mouse, printers, appearance, desktop, notifications,
                  wallpaper, accessibility, users, privacy, datetime, region,
                  updates, backup, default-applications, about, applications,
                  or a component name such as clock.
  --join SSID     Open the network page and join this Wi-Fi network.
  --preferences [KEY]  Open Settings' own preferences, at KEY.
  -V, --version   Show the version.
  -h, --help      Show this help.

Keys: Ctrl+F search, Alt+Up/Down previous/next category, F1 help, Ctrl+Q quit.
Configuration: ~/.config/rot/settings.toml [keys] (see
/usr/share/rot/settings.toml).";

fn main() {
    let mut page = None;
    let mut join = None;
    let argv = standard::argv(std::env::args_os().skip(1));
    let mut words = argv.text().into_iter();
    while let Some(a) = words.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            "--join" => match words.next() {
                Some(s) if !s.is_empty() && s.len() <= MAX_SSID => join = Some(s),
                _ => {
                    eprintln!(
                        "rot-settings: --join needs a network name of 1 to {MAX_SSID} bytes\n\n{USAGE}"
                    );
                    std::process::exit(2);
                }
            },
            p if !p.starts_with('-') && page.is_none() => page = Some(p.to_string()),
            o => {
                eprintln!("rot-settings: unknown argument {o:?}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    if let Err(e) = run(app::Start { page, join }, argv.preferences) {
        eprintln!("rot-settings: {e:#}");
        std::process::exit(1);
    }
}

pub fn env() -> Result<rot_desktop::store::Env> {
    rot_desktop::store::Env::system(schemas::all(), |layers| {
        rot_wm::validate_layers(layers).map(|_| ())
    })
}

const MAX_SSID: usize = 32;

fn run(page: app::Start, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    let env = env()?;
    let host = host::Host::system();
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Settings", "org.rot.Settings", WindowSize::Standard),
            app::Settings::build(ui, loaded, component, env, host, page, preferences),
        )
    })?;
    Ok(())
}
