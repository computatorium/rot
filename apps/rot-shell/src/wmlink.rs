use std::thread;
use std::time::Duration;

use rot_desktop::wm;
use rot_sys::cancel::CancelToken;
use rot_ui::Waker;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Msg;
use crate::sys::PROGRAM;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WinInfo {
    pub id: u64,
    pub app_id: String,
    pub title: String,
    pub identifier: String,
    pub floating: bool,
    pub fullscreen: bool,
    pub sticky: bool,
    pub above: bool,
    pub maximized: bool,
    pub minimized: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MenuOpen {
    pub window: WinInfo,
    pub output: String,
    pub x: f64,
    pub y: f64,
    pub tags: Vec<String>,
    pub outputs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Switch {
    pub index: usize,
    pub windows: Vec<WinInfo>,
    pub output: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Layouts {
    pub layouts: Vec<String>,
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Capturing {
    pub programs: Vec<String>,
}

impl Capturing {
    pub fn others(&self) -> Vec<&str> {
        self.programs
            .iter()
            .map(String::as_str)
            .filter(|p| *p != PROGRAM)
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum WmEvent {
    Menu(Option<MenuOpen>),
    Switcher(Option<Switch>),
    Keyboard(Option<Layouts>),
    Capture(Capturing),
}

fn open_of(data: &Value) -> bool {
    data.get("open").and_then(Value::as_bool).unwrap_or(false)
}

pub fn parse(v: &Value) -> Option<WmEvent> {
    let data = v.get("data")?.clone();
    match v.get("event")?.as_str()? {
        "menu" => Some(WmEvent::Menu(
            open_of(&data)
                .then(|| serde_json::from_value(data).ok())
                .flatten(),
        )),
        "switcher" => Some(WmEvent::Switcher(
            open_of(&data)
                .then(|| serde_json::from_value(data).ok())
                .flatten(),
        )),
        "keyboard" => Some(WmEvent::Keyboard(serde_json::from_value(data).ok())),
        "capture" => Some(WmEvent::Capture(
            serde_json::from_value(data).unwrap_or_default(),
        )),
        _ => None,
    }
}

const RETRY: Duration = Duration::from_secs(2);

pub fn start(waker: Waker) {
    let spawned = thread::Builder::new()
        .name("rot-shell wm".into())
        .spawn(move || {
            let cancel = CancelToken::new();
            loop {
                for (kind, request) in [
                    ("keyboard", wm::Request::Keyboard {}),
                    ("capture", wm::Request::Capturing {}),
                ] {
                    if let Ok(data) = wm::request(&request) {
                        let ev = json!({"event": kind, "data": data});
                        if let Some(e) = parse(&ev) {
                            waker.send(Msg::Wm(Box::new(e)));
                        }
                    }
                }
                let mut open = true;
                let events = [
                    wm::EventKind::Menu,
                    wm::EventKind::Switcher,
                    wm::EventKind::Keyboard,
                    wm::EventKind::Capture,
                ];
                let _ = wm::subscribe(&events, |v| {
                    if let Some(e) = parse(&v) {
                        open = waker.send(Msg::Wm(Box::new(e)));
                    }
                    open
                });
                if !open {
                    return;
                }
                cancel.wait_timeout(RETRY);
            }
        });
    if let Err(e) = spawned {
        eprintln!("{PROGRAM}: cannot start the window manager link: {e}");
    }
}

pub fn background<E: std::fmt::Display>(
    what: &'static str,
    job: impl FnOnce() -> Result<(), E> + Send + 'static,
) {
    let spawned = thread::Builder::new()
        .name(format!("{PROGRAM} {what}"))
        .spawn(move || {
            if let Err(e) = job() {
                eprintln!("{PROGRAM}: {what}: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("{PROGRAM}: {what}: cannot start a worker thread: {e}");
    }
}
