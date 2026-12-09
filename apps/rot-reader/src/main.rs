mod app;
mod config;
mod convert;
mod engine;
mod print;
mod state;
mod view;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "Usage: rot-reader [FILE] [--page N] [--preferences [KEY]]\n\n\
Reads PDF, EPUB, XPS, FB2, CBZ and other documents.\n\n\
  -p, --page N         Open at page N (the first page is 1).\n\
  --preferences [KEY]  Open Preferences, at KEY if given.\n\
  --version            Show the version.\n\
  -h, --help           Show this help.";

pub struct Start {
    pub path: Option<PathBuf>,
    pub page: Option<usize>,
    pub preferences: Option<Option<String>>,
}

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    if argv.version {
        println!("rot-reader {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let mut start = Start {
        path: None,
        page: None,
        preferences: argv.preferences,
    };
    let mut args = argv.rest.into_iter();
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("-p" | "--page") => {
                let n = args
                    .next()
                    .and_then(|v| v.to_str().and_then(|s| s.parse::<usize>().ok()))
                    .filter(|n| *n > 0);
                match n {
                    Some(n) => start.page = Some(n - 1),
                    None => {
                        eprintln!("rot-reader: --page needs a page number\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                }
            }
            _ if a.as_encoded_bytes().starts_with(b"-") => {
                eprintln!("rot-reader: unknown option {a:?}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => start.path = Some(PathBuf::from(a)),
        }
    }
    match run(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-reader: {e:#}");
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
            WindowSpec::toplevel("Reader", "org.rot.Reader", 1100, 800),
            app::Reader::build(ui, loaded, component, start),
        )
    })?;
    Ok(())
}
