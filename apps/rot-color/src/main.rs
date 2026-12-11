#![forbid(unsafe_code)]
mod app;
mod cmd;
mod config;
mod contrast;
mod derive;
mod formats;
mod palette;
mod pick;
mod store;
mod swatches;

use std::process::ExitCode;

use anyhow::{Result, bail};
use rot_theme::Rgba;
use rot_ui::standard;
use rot_ui::{WindowSize, WindowSpec};

pub const USAGE: &str = "\
Usage: rot-color [COLOR] [--preferences [KEY]]
       rot-color pick [--format hex|rgb|hsl|hsv|oklch|lab]

Pick colors from the screen, convert them between sRGB, HSL, HSV, OKLCH and
Lab, check WCAG and APCA contrast, derive tints and harmonies, and keep
palettes. COLOR is any CSS color such as #3366cc, rgb(51 102 204) or
oklch(55% 0.15 260).

pick   Choose a pixel on the screen, print it in the format asked for and exit.
       Uses rot-capture's picker.

Palettes are GIMP .gpl files in ~/.local/share/rot/color/palettes. They can be
imported from and exported to .gpl, .css, .json and plain list files.";

fn pick_once(format: &str) -> Result<()> {
    let f = formats::Format::parse(format).unwrap_or_default();
    match pick::pick()? {
        Some(c) => {
            let style = formats::Style {
                uppercase: false,
                alpha: true,
            };
            println!("{}", formats::render(c, f, style));
            Ok(())
        }
        None => bail!("nothing was picked"),
    }
}

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    let words = argv.text();
    if words.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if words.first().is_some_and(|w| w == "pick") {
        let format = match words.get(1..) {
            Some([flag, value]) if flag == "--format" => value.clone(),
            Some([]) => "hex".to_owned(),
            _ => {
                eprintln!("rot-color: pick takes only --format FORMAT\n\n{USAGE}");
                return ExitCode::from(2);
            }
        };
        return rot_core::cli::finish("rot-color", pick_once(&format));
    }
    if words.len() > 1 {
        eprintln!("rot-color: expected one color\n\n{USAGE}");
        return ExitCode::from(2);
    }
    let initial = match words.first().map(|w| Rgba::parse_css(w)) {
        Some(Ok(c)) => Some(c),
        Some(Err(e)) => {
            eprintln!("rot-color: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
        None => None,
    };
    match run(initial, argv.preferences) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-color: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(initial: Option<Rgba>, preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Color", "org.rot.Color", WindowSize::Compact),
            app::ColorApp::build(ui, loaded, component, initial, preferences),
        )
    })?;
    Ok(())
}
