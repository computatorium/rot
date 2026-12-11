use std::path::{Path, PathBuf};

use toml::Table;

use crate::greeter::{
    CONFIG, Flag, Greeter, Kind, Session, command_of, read_sessions, validate, with_command,
};
use crate::helper;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Flag(Flag, bool),
    Kind(Kind),
    Session(String),
}

const HEADER: &str = "# greetd. Written by Rot Settings (Login). The greeter runs as the \
unprivileged `greeter` user.\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginState {
    pub greeter: Greeter,
    pub sessions: Vec<Session>,

    pub autologin: bool,
}

pub fn parse_state(text: &str, sessions: Vec<Session>) -> Result<LoginState, String> {
    let t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let command =
        command_of(&t).ok_or_else(|| format!("{CONFIG} has no default_session command"))?;
    Ok(LoginState {
        greeter: Greeter::parse(command)?,
        sessions,
        autologin: t.contains_key("initial_session"),
    })
}

pub fn read_state(path: &Path, dirs: &[PathBuf]) -> Result<LoginState, String> {
    let text = rot_sys::fsutil::read_opt(path)
        .map_err(|e| format!("{}: {e:#}", path.display()))?
        .ok_or_else(|| {
            format!(
                "{} does not exist: greetd is not set up on this system.",
                path.display()
            )
        })?;
    parse_state(&text, read_sessions(dirs))
}

pub fn apply(text: &str, change: &Change) -> Result<String, String> {
    let t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let current = Greeter::parse(command_of(&t).ok_or("no default_session command")?);
    let mut g = match (change, current) {
        (Change::Kind(kind), Err(_)) => Greeter::default().into_kind(*kind),
        (_, current) => current?,
    };
    match change {
        Change::Flag(flag, on) => g.set(*flag, *on),
        Change::Kind(kind) => g = g.into_kind(*kind),
        Change::Session(command) => {
            if command.trim().is_empty() || command.contains(['\n', '\r']) {
                return Err("That session has no command.".into());
            }
            g.cmd = Some(command.clone());
        }
    }
    let body = toml::to_string(&with_command(text, &g)?)
        .map_err(|e| format!("cannot write the file: {e}"))?;
    let out = format!("{HEADER}{body}");
    validate(&out, Some(text))?;
    Ok(out)
}

pub fn change(dest: &Path, change: &Change) -> Result<(), String> {
    let old = rot_sys::fsutil::read_opt(dest)
        .map_err(|e| format!("{}: {e:#}", dest.display()))?
        .ok_or_else(|| format!("{} does not exist.", dest.display()))?;
    let new = apply(&old, change)?;

    if toml::from_str::<Table>(&new).ok() == toml::from_str::<Table>(&old).ok() {
        return Ok(());
    }
    helper::run(&["greeter-config"], Some(new.as_bytes())).map(|_| ())
}

pub fn set(change_to: &Change) -> Result<(), String> {
    change(Path::new(CONFIG), change_to)
}
