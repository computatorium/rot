use std::path::{Path, PathBuf};

use rot_core::greeter::{CONFIG, Greeter, command_of, validate};
use rot_core::helper;
use toml::{Table, Value};

use crate::live::Op;

pub const SESSION_DIRS: [&str; 2] = ["/usr/share/wayland-sessions", "/usr/share/xsessions"];

const HEADER: &str = "# greetd. Written by Rot Settings (Login). The greeter runs as the \
unprivileged `greeter` user.\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub name: String,

    pub command: String,
    pub x11: bool,
}

pub fn parse_session(text: &str, x11: bool) -> Option<Session> {
    let (mut name, mut exec, mut hidden, mut inside) = (None, None, false, false);
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            inside = l == "[Desktop Entry]";
        } else if inside && let Some((k, v)) = l.split_once('=') {
            match k.trim() {
                "Name" if name.is_none() => name = Some(v.trim().to_string()),
                "Exec" => exec = Some(v.trim().to_string()),
                "Hidden" | "NoDisplay" if v.trim() == "true" => hidden = true,
                _ => {}
            }
        }
    }
    let exec = exec.filter(|e| !e.is_empty())?;
    if hidden {
        return None;
    }
    let command = if x11 {
        format!("startx /usr/bin/env {exec}")
    } else {
        exec
    };
    Some(Session {
        name: name.unwrap_or_else(|| command.clone()),
        command,
        x11,
    })
}

pub fn read_sessions(dirs: &[PathBuf]) -> Vec<Session> {
    let mut out = Vec::new();
    for dir in dirs {
        let x11 = dir.file_name().is_some_and(|n| n == "xsessions");
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let mut found: Vec<Session> = files
            .iter()
            .filter_map(|p| rot_sys::fsutil::read_capped(p, 1 << 20).ok())
            .filter_map(|t| parse_session(&t, x11))
            .collect();
        found.sort_by_key(|a| a.name.to_lowercase());
        out.extend(found);
    }
    out
}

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
    let mut t: Table = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let mut g = Greeter::parse(command_of(&t).ok_or("no default_session command")?)?;
    match op {
        Op::LoginFlag { flag, on } => g.set(*flag, *on),
        Op::LoginSession { command } => {
            if command.trim().is_empty() || command.contains(['\n', '\r']) {
                return Err("That session has no command.".into());
            }
            g.cmd = Some(command.clone());
        }
        _ => return Err("not a login setting".into()),
    }
    t.get_mut("default_session")
        .and_then(Value::as_table_mut)
        .ok_or("no [default_session]")?
        .insert("command".into(), Value::String(g.render()));
    let body = toml::to_string(&t).map_err(|e| format!("cannot write the file: {e}"))?;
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
