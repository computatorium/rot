//! `rot-shell`: the Rot bar and notification daemon in one process.
//!
//! `rot-shell` runs the shell; `rot-shell msg dnd on|off|toggle|status`
//! talks to a running one.

mod app;
mod bar;
mod bus;
mod config;
mod dbusmenu;
mod ipc;
mod modules;
mod notes;
mod notify;
mod notifyd;
mod proto;
mod shell;
mod sys;
mod target;
mod tray;
#[cfg(test)]
mod ui_tests;

use std::process::ExitCode;

use serde_json::json;

/// What the workers, the D-Bus server and the control socket tell the loop.
pub enum Msg {
    Battery(Option<sys::Battery>),
    Network(sys::NetState),
    Volume(Option<sys::Vol>),
    Notify(Box<notify::Incoming>),
    CloseNotification(u32),
    /// The do-not-disturb flag changed.
    Dnd,
    /// Tags and titles from the protocol thread.
    Protos(Box<proto::Protos>),
    /// The notification expiry for this deadline (ms) is due.
    Expiry(u64),
    /// The session-bus connection came or went (the UI calls through it).
    Session(Option<zbus::Connection>),
    /// A tray item appeared or changed.
    TrayItem(Box<tray::Item>),
    /// A tray item left.
    TrayGone(String),
    /// The watcher changed hands: every item is gone until it re-registers.
    TrayClear,
    /// A tray item's menu was reread.
    TrayMenu(String, Option<rot_ui::Menu>),
    /// The clock boundary passed.
    Tick,
}

const USAGE: &str = "usage: rot-shell [--version]\n       rot-shell msg dnd on|off|toggle|status";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => run(),
        ["--version"] | ["-V"] => {
            println!("rot-shell {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["msg", "dnd", mode @ ("on" | "off" | "toggle")] => {
            send(json!({"v":1,"request":"dnd","mode":mode}))
        }
        ["msg", "dnd", "status"] | ["msg", "status"] => send(json!({"v":1,"request":"status"})),
        _ => {
            eprintln!("rot-shell: unknown arguments\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn send(req: serde_json::Value) -> ExitCode {
    match ipc::client(&req) {
        Ok(r) if r.get("ok") == Some(&serde_json::Value::Bool(true)) => {
            println!("{}", r.get("data").unwrap_or(&serde_json::Value::Null));
            ExitCode::SUCCESS
        }
        Ok(r) => {
            eprintln!(
                "rot-shell: {}",
                r.get("error")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("request failed")
            );
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("rot-shell: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> ExitCode {
    let cfg = match config::load() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rot-shell: {e:#}");
            return ExitCode::from(2);
        }
    };
    match app::run(cfg) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-shell: {e:#}");
            ExitCode::FAILURE
        }
    }
}
