use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use clap::Subcommand;
use rot_core::cli::emit;
use rot_core::greeter::{CONFIG, Flag, Kind, session_dirs};
use rot_core::login::{self, Change, LoginState};
use rot_core::{fmt, usage};
use serde::Serialize;

use crate::ui::Switch;

#[derive(Subcommand)]
pub enum LoginCmd {
    #[command(
        about = "Show the login screen settings",
        long_about = "Show which greeter the login screen uses, its options and the session it starts. Needs greetd."
    )]
    Status,

    #[command(
        about = "Show or choose the login screen program",
        long_about = "Without an argument, show the greeter. With rot or tuigreet, switch to it; that asks for administrator authorization through rot-helper."
    )]
    Greeter {
        #[arg(value_parser = ["rot", "tuigreet"], help = "rot or tuigreet; omit to show the current one")]
        kind: Option<String>,
    },

    #[command(
        about = "Show or choose the session that starts after sign-in",
        long_about = "Without an argument, show the session command and list the installed sessions. With a session name or command, use it."
    )]
    Session {
        #[arg(
            help = "Session name from `rot login status` or a command; omit to show the current one"
        )]
        session: Option<String>,
    },

    #[command(
        about = "Show or change a tuigreet option",
        long_about = "Options of the text greeter: time (show the clock), remember (the last user), remember-session (the last session) and asterisks (echo * for typed characters).",
        after_help = "Example:\n  rot login option time on"
    )]
    Option {
        #[arg(value_parser = ["time", "remember", "remember-session", "asterisks"], help = "Option name")]
        name: String,
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<Switch>,
    },
}

impl LoginCmd {
    pub fn reports(&self) -> bool {
        match self {
            LoginCmd::Status => true,
            LoginCmd::Greeter { kind } => kind.is_none(),
            LoginCmd::Session { session } => session.is_none(),
            LoginCmd::Option { state, .. } => state.is_none(),
        }
    }
}

#[derive(Serialize)]
struct Report {
    greeter: &'static str,
    session: Option<String>,
    time: bool,
    remember: bool,
    remember_session: bool,
    asterisks: bool,
    autologin: bool,
    sessions: Vec<Installed>,
}

#[derive(Serialize)]
struct Installed {
    name: String,
    command: String,
    x11: bool,
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Rot => "rot",
        Kind::Tuigreet => "tuigreet",
    }
}

fn flag_of(name: &str) -> Option<Flag> {
    match name {
        "time" => Some(Flag::Time),
        "remember" => Some(Flag::Remember),
        "remember-session" => Some(Flag::RememberSession),
        "asterisks" => Some(Flag::Asterisks),
        _ => None,
    }
}

fn report(s: &LoginState) -> Report {
    Report {
        greeter: kind_name(s.greeter.kind),
        session: s.greeter.cmd.clone(),
        time: s.greeter.time,
        remember: s.greeter.remember,
        remember_session: s.greeter.remember_session,
        asterisks: s.greeter.asterisks,
        autologin: s.autologin,
        sessions: s
            .sessions
            .iter()
            .map(|x| Installed {
                name: x.name.clone(),
                command: x.command.clone(),
                x11: x.x11,
            })
            .collect(),
    }
}

pub fn run(json: bool, cmd: LoginCmd) -> Result<()> {
    let dirs: Vec<PathBuf> = session_dirs();
    let read = || login::read_state(Path::new(CONFIG), &dirs).map_err(|e| anyhow!(e));
    let done = |c: Change| login::set(&c).map_err(|e| anyhow!(e));
    match cmd {
        LoginCmd::Status => emit(json, &report(&read()?), |r| {
            print!(
                "{}",
                fmt::kv(&[
                    ("Greeter", r.greeter.to_string()),
                    ("Session", r.session.clone().unwrap_or_default()),
                    (
                        "Automatic sign-in",
                        if r.autologin { "yes" } else { "no" }.to_string()
                    ),
                ])
            );
            let mut t = fmt::Table::new(&["Session", "Command"]);
            for s in &r.sessions {
                t.row([s.name.clone(), s.command.clone()]);
            }
            crate::ui::print_table(&t);
        }),
        LoginCmd::Greeter { kind: None } => {
            emit(json, &kind_name(read()?.greeter.kind), |k| println!("{k}"))
        }
        LoginCmd::Greeter { kind: Some(k) } => {
            let kind = Kind::ALL
                .into_iter()
                .find(|c| kind_name(*c) == k)
                .ok_or_else(|| anyhow!("use rot or tuigreet"))?;
            done(Change::Kind(kind))
        }
        LoginCmd::Session { session: None } => emit(json, &read()?.greeter.cmd, |c| {
            println!("{}", c.clone().unwrap_or_default())
        }),
        LoginCmd::Session { session: Some(s) } => {
            let command = read()?
                .sessions
                .iter()
                .find(|x| x.name == s)
                .map_or(s, |x| x.command.clone());
            done(Change::Session(command))
        }
        LoginCmd::Option { name, state: None } => {
            let Some(flag) = flag_of(&name) else {
                usage!("no option {name:?}");
            };
            let on = read()?.greeter.get(flag);
            emit(json, &on, |on| {
                println!("{}", if *on { "on" } else { "off" })
            })
        }
        LoginCmd::Option {
            name,
            state: Some(s),
        } => {
            let Some(flag) = flag_of(&name) else {
                usage!("no option {name:?}");
            };
            done(Change::Flag(flag, s.on()))
        }
    }
}
