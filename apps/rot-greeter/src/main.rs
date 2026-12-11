#![forbid(unsafe_code)]
mod app;
mod greetd;
mod state;

use anyhow::Result;
use rot_ui::{WindowSize, WindowSpec, standard};
use serde::Deserialize;

const SCHEMA: &str = include_str!("../data/greeter.schema.toml");

pub const USAGE: &str = "\
Usage: rot-greeter [--session COMMAND]

The graphical login screen. greetd starts it inside rot-wm --greeter and it
talks to greetd over $GREETD_SOCK.

  --session COMMAND  The session offered first when the last one is unknown
                     (default: desktop.session in rot.toml).
  --version          Show the version.
  -h, --help         Show this help.

Sessions are the desktop files in /usr/share/wayland-sessions and
/usr/share/xsessions. The last user and session are remembered in
~/.local/state/rot/greeter.toml of the greeter user.";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub greeter: Look,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Look {
    pub animation: bool,
}

fn parse(args: &[String]) -> Result<Option<String>, String> {
    match args {
        [] => Ok(None),
        [flag, command] if flag == "--session" => Ok(Some(command.clone())),
        [flag] if flag == "--session" => Err("--session needs a command".into()),
        [other, ..] => Err(format!("unknown argument {other:?}")),
    }
}

fn main() {
    rot_sys::secret::harden_process();
    let argv = standard::argv(std::env::args_os().skip(1));
    let words = argv.text();
    if words.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return;
    }
    let session = match parse(&words) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rot-greeter: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = run(session) {
        eprintln!("rot-greeter: {e:#}");
        std::process::exit(1);
    }
}

fn configured_session() -> Option<String> {
    rot_core::config::load(None)
        .ok()
        .and_then(|c| c.desktop.session)
        .filter(|s| !s.is_empty())
}

fn run(session: Option<String>) -> Result<()> {
    let session = session.or_else(configured_session);
    let read = standard::Config::<Config>::start(SCHEMA, &[])?;
    rot_ui::check_display()?;
    rot_ui::run(read, move |ui, loaded, component| {
        (
            WindowSpec::sized(ui, "Login", "org.rot.Greeter", WindowSize::Compact),
            app::Greeter::build(ui, loaded, component, session),
        )
    })?;
    Ok(())
}
