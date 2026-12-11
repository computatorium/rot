#![forbid(unsafe_code)]
mod app;
mod consent;
mod portal;
mod shortcuts;

use std::process::ExitCode;

use serde::Deserialize;

const SCHEMA: &str = include_str!("../data/filechooser.schema.toml");

const USAGE: &str = "\
Usage: rot-file-chooser

The xdg-desktop-portal FileChooser and GlobalShortcuts backend of the Rot
session: when an app asks the portal to open or save files, it shows Rot's
file dialog over that app's window; when an app asks for keys that work in
every app, it asks you which keys to give it and rot-wm delivers them. D-Bus
starts it as org.freedesktop.impl.portal.desktop.rot. `rot shortcuts`
lists and revokes the keys apps were given.

  --version  Show the version.
  -h, --help Show this help.

Configuration: ~/.config/rot/filechooser.toml over /etc/rot/filechooser.toml.";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub file_chooser: Prefs,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Prefs {
    pub show_hidden: bool,
}

fn main() -> ExitCode {
    let words = rot_ui::standard::argv(std::env::args_os().skip(1)).text();
    match words
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => run(),
        ["-h" | "--help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("rot-file-chooser: unknown arguments\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run() -> ExitCode {
    let read = match rot_ui::standard::Config::<Config>::start(SCHEMA, &[]) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("rot-file-chooser: {e:#}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = rot_ui::check_display() {
        eprintln!("rot-file-chooser: {e:#}");
        return ExitCode::FAILURE;
    }
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let own = tokens.clone();
    match rot_ui::run_multi(
        "File chooser",
        "org.rot.FileChooser",
        &tokens,
        read,
        move |loaded, component| app::Chooser::new(loaded, component, own),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-file-chooser: {e:#}");
            ExitCode::FAILURE
        }
    }
}
