use std::path::{Path, PathBuf};

use rot_core::greeter::{
    CONFIG, Greeter, Session, command_of, read_sessions, validate, with_command,
};
use rot_core::helper;
use toml::Table;

use crate::live::Op;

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

pub fn apply(text: &str, op: &Op) -> Result<String, String> {
    let t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let mut g = Greeter::parse(command_of(&t).ok_or("no default_session command")?)?;
    match op {
        Op::LoginFlag { flag, on } => g.set(*flag, *on),
        Op::LoginKind { kind } => g = g.into_kind(*kind),
        Op::LoginSession { command } => {
            if command.trim().is_empty() || command.contains(['\n', '\r']) {
                return Err("That session has no command.".into());
            }
            g.cmd = Some(command.clone());
        }
        _ => return Err("not a login setting".into()),
    }
    let body = toml::to_string(&with_command(text, &g)?)
        .map_err(|e| format!("cannot write the file: {e}"))?;
    let out = format!("{HEADER}{body}");
    validate(&out, Some(text))?;
    Ok(out)
}

pub fn change(dest: &Path, op: &Op) -> Result<(), String> {
    let old = rot_sys::fsutil::read_opt(dest)
        .map_err(|e| format!("{}: {e:#}", dest.display()))?
        .ok_or_else(|| format!("{} does not exist.", dest.display()))?;
    let new = apply(&old, op)?;

    if toml::from_str::<Table>(&new).ok() == toml::from_str::<Table>(&old).ok() {
        return Ok(());
    }
    helper::run(&["greeter-config"], Some(new.as_bytes())).map(|_| ())
}

pub fn act(op: &Op) -> Result<(), String> {
    change(Path::new(CONFIG), op)
}
