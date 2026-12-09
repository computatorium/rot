mod app;
mod cli;
mod config;
mod edit;
mod folder;
mod load;
mod strip;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub struct Start {
    pub paths: Vec<PathBuf>,
    pub fullscreen: bool,
    pub slideshow: bool,
    pub preferences: Option<Option<String>>,
}

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    if argv.version {
        println!("rot-image {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let mut args: Vec<OsString> = argv.rest;
    if let Some(first) = args.first().and_then(|a| a.to_str()).map(str::to_string) {
        let rest: Vec<String> = args
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if let Some(result) = cli::run(&first, rest) {
            return rot_core::cli::finish("rot-image", result);
        }
    }
    let mut start = Start {
        paths: Vec::new(),
        fullscreen: false,
        slideshow: false,
        preferences: argv.preferences,
    };
    for a in args.drain(..) {
        match a.to_str() {
            Some("-h" | "--help") => {
                println!("{}", cli::USAGE);
                return ExitCode::SUCCESS;
            }
            Some("-f" | "--fullscreen") => start.fullscreen = true,
            Some("-s" | "--slideshow") => start.slideshow = true,
            _ if a.as_encoded_bytes().starts_with(b"-") => {
                eprintln!("rot-image: unknown option {a:?}\n\n{}", cli::USAGE);
                return ExitCode::from(2);
            }
            _ => start.paths.push(PathBuf::from(a)),
        }
    }
    match run(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-image: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(start: Start) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Image", "org.rot.Image", 1100, 760),
            app::Viewer::build(ui, loaded, component, start),
        )
    })?;
    Ok(())
}
