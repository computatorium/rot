#![forbid(unsafe_code)]
mod app;
mod auth;

use std::process::ExitCode;

use serde::Deserialize;

const SCHEMA: &str = include_str!("../data/lock.schema.toml");

const USAGE: &str = "\
Usage: rot-lock

Locks the Wayland session (ext-session-lock-v1) until you sign in again with
your password, or with an enrolled finger when lock.fingerprint is on. rot-wm
starts it for idle.lock_command: on the lock binding, after lock_after,
before sleep and for `loginctl lock-session`. If it stops, the session stays
locked and rot-wm starts it again.

  --version  Show the version.
  -h, --help Show this help.

Configuration: ~/.config/rot/lock.toml over /etc/rot/lock.toml.";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub lock: Look,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Look {
    pub fingerprint: bool,
    pub animation: bool,
}

fn main() -> ExitCode {
    rot_sys::secret::harden_process();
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
            eprintln!("rot-lock: unknown arguments\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run() -> ExitCode {
    let Some(user) = rot_sys::user::user_name(rot_sys::user::uid()) else {
        eprintln!("rot-lock: your user name could not be read, so nobody could unlock");
        return ExitCode::FAILURE;
    };
    let read = match rot_ui::standard::Config::<Config>::start(SCHEMA, &[]) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("rot-lock: {e:#}");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = rot_ui::check_display() {
        eprintln!("rot-lock: {e:#}");
        return ExitCode::FAILURE;
    }
    let tokens = rot_ui::theme::load_tokens_or_builtin();
    let own = tokens.clone();
    match rot_ui::run_multi(
        "Lock screen",
        "org.rot.Lock",
        &tokens,
        read,
        move |loaded, component| app::Locker::new(loaded, component, own, user),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-lock: {e:#}");
            ExitCode::FAILURE
        }
    }
}
