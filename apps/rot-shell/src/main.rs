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

use std::process::ExitCode;

use serde_json::json;

pub enum Msg {
    Battery(Option<sys::Battery>),
    Network(sys::NetState),
    Volume(Option<sys::Vol>),
    Notify(Box<notify::Incoming>),
    CloseNotification(u32),

    Dnd,

    Protos(Box<proto::Protos>),

    Expiry(u64),

    Session(Option<zbus::Connection>),

    TrayItem(Box<tray::Item>),

    TrayGone(String),

    TrayClear,

    TrayMenu(String, Option<rot_ui::Menu>),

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
    let read = match rot_ui::standard::Config::<config::Config>::start(
        config::SCHEMA,
        config::MIGRATIONS,
    ) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rot-shell: {e:#}");
            return ExitCode::from(2);
        }
    };
    match app::run(read) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-shell: {e:#}");
            ExitCode::FAILURE
        }
    }
}
