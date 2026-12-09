mod app;
mod cache;
mod config;
mod grid;
mod install;
mod meta;
mod rows;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-fonts [FONT_FILE...] [--preferences [KEY]]

Browse the installed font families with a live preview, filter them by
category, language and monospace, read their metadata, OpenType features and
variable axes, inspect every character, compare fonts side by side, install
and remove fonts for your user, and choose the interface, document and
monospace fonts.

A FONT_FILE (.ttf, .otf, .ttc or .otc) is shown as a preview without being
installed; choose File > Install Fonts to add it to ~/.local/share/fonts.

Keys: Ctrl+F search, Ctrl+O install, Delete remove, F8 add to the comparison,
Ctrl+1 to Ctrl+4 switch tabs, Ctrl+Shift+C copy the selected character (all
rebindable in Preferences).";

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    let mut files = Vec::new();
    for a in &argv.rest {
        match a.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ if a.as_encoded_bytes().starts_with(b"-") => {
                eprintln!("rot-fonts: unknown option {a:?}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    match run(files, argv.preferences) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-fonts: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(files: Vec<PathBuf>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Fonts", "org.rot.Fonts", 1100, 720),
            app::Fonts::build(ui, loaded, component, files, preferences),
        )
    })?;
    Ok(())
}
