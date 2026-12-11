#![forbid(unsafe_code)]
mod app;
mod bar;
mod bus;
mod cheatsheet;
mod command;
mod config;
mod dbusmenu;
mod ipc;
mod modules;
mod notes;
mod notify;
mod notifyd;
mod overlay;
mod polkit;
mod polkit_ui;
mod popover;
mod preview;
mod proto;
mod quick;
mod shell;
mod sys;
mod target;
mod tray;
mod wmlink;

use std::process::ExitCode;

use serde_json::json;

pub enum Msg {
    Battery(Option<sys::Battery>),
    Network(sys::Net),
    Bluetooth(Option<rot_desktop::bluez::BtState>),
    NetDetail(Option<rot_desktop::nm::NetState>),
    Profiles(Option<rot_desktop::power::Profiles>),
    Audio(Result<rot_desktop::audio::AudioState, String>),
    QuickProblem(String),
    Bindings(Result<Vec<cheatsheet::Shortcut>, String>),
    Mic(Result<rot_desktop::audio::Vol, String>),
    Blockers(
        rot_desktop::session::Leave,
        Vec<rot_desktop::session::Blocker>,
    ),
    Volume(Option<sys::Vol>),
    Notify(Box<notify::Incoming>),
    CloseNotification(u32),

    Command(command::Command),

    Protos(Box<proto::Protos>),

    Expiry(u64),

    Session(Option<zbus::Connection>),

    TrayItem(Box<tray::Item>),

    TrayGone(String),

    TrayClear,

    TrayMenu(String, Option<rot_ui::Menu>),

    Tick(u64),

    Wm(Box<wmlink::WmEvent>),

    Thumb(u64, rot_ui::Image),

    System(Option<zbus::Connection>),

    Brightness(Option<sys::Backlight>),

    Media(Option<sys::Track>),

    Polkit(Box<polkit::Event>),

    OsdHide(u64),

    Autohide(u64),
}

const USAGE: &str = "\
Usage: rot-shell
       rot-shell msg REQUEST

The Rot bar, notifications, tray and on-screen displays.

  msg dnd on|off|toggle|status
  msg volume up|down|mute
  msg mic mute    Mute or unmute the microphone.
  msg brightness up|down|set PERCENT
  msg media play-pause|next|previous
  msg notifications toggle|clear
  msg osk on|off|toggle
  msg session     Open the session menu (lock, sleep, log out, restart, shut down).
  msg bindings    Show the compositor's key bindings.
  --version       Show the version.
  -h, --help      Show this help.

Configuration: ~/.config/rot/shell.toml (see /usr/share/rot/shell.toml).";

fn main() -> ExitCode {
    let args = rot_ui::standard::argv(std::env::args_os().skip(1)).text();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => run(),
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["msg", "dnd", mode @ ("on" | "off" | "toggle")] => {
            send(json!({"v":1,"request":"dnd","mode":mode}))
        }
        ["msg", "volume", action @ ("up" | "down" | "mute")] => {
            send(json!({"v":1,"request":"volume","action":action}))
        }
        ["msg", "brightness", action @ ("up" | "down")] => {
            send(json!({"v":1,"request":"brightness","action":action}))
        }
        ["msg", "brightness", "set", percent] => match percent.parse::<u8>() {
            Ok(p) => send(json!({"v":1,"request":"brightness","action":"set","percent":p})),
            Err(_) => {
                eprintln!("rot-shell: brightness: {percent:?} is not a percent\n{USAGE}");
                ExitCode::from(2)
            }
        },
        [
            "msg",
            "media",
            action @ ("play-pause" | "next" | "previous"),
        ] => send(json!({"v":1,"request":"media","action":action})),
        ["msg", "notifications", action @ ("toggle" | "clear")] => {
            send(json!({"v":1,"request":"notifications","action":action}))
        }
        ["msg", "session"] => send(json!({"v":1,"request":"session"})),
        ["msg", "bindings"] => send(json!({"v":1,"request":"bindings"})),
        ["msg", "mic", "mute"] => send(json!({"v":1,"request":"mic","action":"mute"})),
        ["msg", "osk", mode @ ("on" | "off" | "toggle")] => {
            match rot_desktop::wm::action(&format!("osk {mode}")) {
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("rot-shell: {e}");
                    ExitCode::FAILURE
                }
            }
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
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    let read =
        match rot_ui::standard::Config::<config::Config>::start(config::SCHEMA, config::MIGRATIONS)
        {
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
