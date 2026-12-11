use std::thread;

pub use rot_desktop::audio::Vol;
use rot_desktop::audio::{self, DEFAULT_SINK as SINK, Reader};
use rot_desktop::backend::Reporter;
pub use rot_desktop::brightness::Backlight;
pub use rot_desktop::mpris::{Control, Track};
pub use rot_desktop::upower::{Battery, BatteryState};
use rot_desktop::{abus, bluez, brightness, mpris, nm, power, upower};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::Waker;
use zbus::Connection;

use crate::Msg;
use crate::tray::Tx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetState {
    Unavailable,
    Offline,
    Wired,
    Wifi(u8),
    Other(String),
}

pub use rot_desktop::nm::VpnState;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Net {
    pub link: NetState,
    pub vpn: Option<VpnState>,
    pub portal: Option<String>,
}

impl Net {
    pub const UNAVAILABLE: Net = Net {
        link: NetState::Unavailable,
        vpn: None,
        portal: None,
    };
}

impl From<Option<nm::Status>> for Net {
    fn from(s: Option<nm::Status>) -> Net {
        let Some(s) = s else {
            return Net::UNAVAILABLE;
        };
        let link = match s.primary {
            nm::Primary::Offline => NetState::Offline,
            nm::Primary::Wired => NetState::Wired,
            nm::Primary::Wifi(s) => NetState::Wifi(s),
            nm::Primary::Other(n) => NetState::Other(n),
        };
        Net {
            link,
            vpn: s.vpn,
            portal: s.portal,
        }
    }
}

pub const PROGRAM: &str = "rot-shell";

pub async fn battery(conn: &Connection, tx: &Tx) -> Result<(), String> {
    upower::watch_battery(conn, PROGRAM, "battery module", |b| {
        tx.send(Msg::Battery(b))
    })
    .await
}

pub async fn network(conn: &Connection, tx: &Tx) -> Result<(), String> {
    nm::watch_status(conn, PROGRAM, "network module", |p| {
        tx.send(Msg::Network(p.into()))
    })
    .await
}

pub async fn bluetooth(conn: &Connection, tx: &Tx) -> Result<(), String> {
    bluez::watch_state(conn, PROGRAM, "bluetooth module", |s| {
        tx.send(Msg::Bluetooth(s.filter(|s| s.adapter.is_some())))
    })
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed {
    Network,
    Power,
}

pub async fn feed(conn: &Connection, tx: &Tx, f: Feed) -> Result<(), String> {
    match f {
        Feed::Network => {
            let mut rep = Reporter::new(PROGRAM, "network panel");
            abus::watch(
                conn,
                &mut rep,
                nm::NM,
                vec![nm::rule(false)?],
                async |c: &Connection| nm::read(c).await.map_err(|e| e.to_string()),
                |n| tx.send(Msg::NetDetail(n)),
            )
            .await
        }
        Feed::Power => {
            let mut rep = Reporter::new(PROGRAM, "power panel");
            abus::watch(
                conn,
                &mut rep,
                power::PPD,
                vec![power::rule(power::PPD)?],
                async |c: &Connection| power::read_profiles(c).await,
                |p| tx.send(Msg::Profiles(p)),
            )
            .await
        }
    }
}

pub fn sound_reader(tx: Waker) -> Reader {
    let reader = Reader::spawn("rot-shell sound", audio::read_state, move |st| {
        tx.send(Msg::Audio(st.clone()))
    });
    reader.refresh();
    reader
}

pub async fn sound_events(reader: Reader) {
    audio::subscribe(
        PROGRAM,
        "sound panel",
        || reader.refresh(),
        audio::mixer_event,
    )
    .await;
}

pub async fn media(conn: &Connection, tx: &Tx) -> Result<(), String> {
    mpris::watch(conn, |t| tx.send(Msg::Media(t))).await
}

pub fn brightness_reader(tx: Waker) -> Reader {
    let reader = Reader::spawn(
        "rot-shell brightness",
        brightness::read,
        move |cur: &Option<Backlight>| tx.send(Msg::Brightness(cur.clone())),
    );
    reader.refresh();
    reader
}

pub fn set_brightness(conn: &Connection, b: &Backlight, value: u32, reader: Option<Reader>) {
    brightness::set(conn, PROGRAM, b.name.clone(), value, move || {
        if let Some(r) = reader {
            r.refresh();
        }
    });
}

pub fn volume_reader(tx: Waker) -> Reader {
    let mut shown: Option<bool> = None;
    Reader::spawn(
        "rot-shell volume",
        || audio::get_volume(SINK),
        move |cur: &Option<Vol>| {
            match (shown, cur.is_some()) {
                (None | Some(true), false) => {
                    eprintln!("rot-shell: volume module hidden: wpctl cannot read the default sink")
                }
                (Some(false), true) => {
                    eprintln!("rot-shell: volume module back: sound server available")
                }
                _ => {}
            }
            shown = Some(cur.is_some());
            tx.send(Msg::Volume(cur.clone()))
        },
    )
}

pub async fn pactl(vol: Reader) {
    audio::subscribe(
        PROGRAM,
        "volume live updates",
        || vol.refresh(),
        audio::sink_event,
    )
    .await;
}

pub fn volume_args(action: VolumeAction, step: u8, max: u16) -> Vec<String> {
    match action {
        VolumeAction::ToggleMute => vec!["set-mute".into(), SINK.into(), "toggle".into()],
        VolumeAction::Up => vec![
            "set-volume".into(),
            "-l".into(),
            format!("{:.2}", f64::from(max) / 100.0),
            SINK.into(),
            format!("{step}%+"),
        ],
        VolumeAction::Down => vec!["set-volume".into(), SINK.into(), format!("{step}%-")],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeAction {
    ToggleMute,
    Up,
    Down,
}

pub fn run_wpctl(args: Vec<String>, vol: Option<Reader>) {
    thread::spawn(move || {
        let Ok(cmd) = Cmd::tool("wpctl") else { return };
        match cmd.args(&args).capture(&CancelToken::new()) {
            Ok(f) if !f.success() => {
                eprintln!("rot-shell: {}", f.describe_failure("wpctl"));
            }
            Err(e) => eprintln!("rot-shell: wpctl: {e:#}"),
            Ok(_) => {}
        }
        if let Some(v) = vol {
            v.refresh();
        }
    });
}
