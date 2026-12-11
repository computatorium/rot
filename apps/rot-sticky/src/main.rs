#![forbid(unsafe_code)]
mod app;
mod cmd;
mod config;
mod instance;
mod note;
mod store;

use anyhow::Result;
use rot_ui::standard;

use crate::instance::Request;

const USAGE: &str = "\
Usage: rot-sticky [new|list|login]

Notes that stay on the desktop. One process owns every note; running
rot-sticky again asks it to act.

  new             Open a new note.
  list            Show the list of notes.
  login           Open the notes at login; exits at once when there are none.
  --version       Show the version.
  -h, --help      Show this help.

Notes are files under $XDG_DATA_HOME/rot/sticky; deleted notes are kept
for 30 days under $XDG_STATE_HOME/rot/sticky-trash.";

enum Cli {
    Run(Request),
    Help,
}

fn parse(args: &[String]) -> Result<Cli, String> {
    match args {
        [] => Ok(Cli::Run(Request::Show)),
        [a] if a == "-h" || a == "--help" => Ok(Cli::Help),
        [a] if a == "new" => Ok(Cli::Run(Request::New)),
        [a] if a == "list" => Ok(Cli::Run(Request::List)),
        [a] if a == "login" => Ok(Cli::Run(Request::Login)),
        [o, ..] => Err(format!("unknown argument {o:?}")),
    }
}

fn main() {
    let argv = standard::argv(std::env::args_os().skip(1));
    let result = match parse(&argv.text()) {
        Ok(Cli::Help) => {
            println!("{USAGE}");
            return;
        }
        Ok(Cli::Run(r)) => run(r),
        Err(e) => {
            eprintln!("rot-sticky: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("rot-sticky: {e:#}");
        std::process::exit(1);
    }
}

fn run(r: Request) -> Result<()> {
    if r == Request::Login && !store::Store::any_notes() {
        return Ok(());
    }
    let lock = match instance::claim(r)? {
        instance::Claim::Owner(lock) => lock,
        instance::Claim::Forwarded => return Ok(()),
    };
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::check_display()?;
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    rot_ui::run_multi(
        "Sticky",
        "org.rot.Sticky",
        &tokens,
        read,
        |loaded, component| app::Sticky::new(loaded, component, &tokens, r, lock),
    )
}
