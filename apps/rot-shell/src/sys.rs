//! Backends of the bar modules, all shared with Rot Settings through
//! rot-desktop: UPower and NetworkManager over D-Bus (signal-driven, on the
//! shared system-bus connection, see `bus`) and PipeWire volume through
//! `pactl subscribe` + `wpctl`. Everything waits on its event source and
//! reports through rot-ui's `Waker`; a module hides while its backend is
//! down and comes back by itself (recovery and logging in rot-desktop).

use std::thread;

pub use rot_desktop::audio::Vol;
use rot_desktop::audio::{self, DEFAULT_SINK as SINK, Reader};
pub use rot_desktop::upower::{Battery, BatteryState};
use rot_desktop::{nm, upower};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::Waker;
use zbus::Connection;

use crate::Msg;
use crate::tray::Tx;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetState {
    /// No NetworkManager: the module hides.
    Unavailable,
    Offline,
    Wired,
    Wifi(u8),
    Other(String),
}

impl From<Option<nm::Primary>> for NetState {
    fn from(p: Option<nm::Primary>) -> NetState {
        match p {
            None => NetState::Unavailable,
            Some(nm::Primary::Offline) => NetState::Offline,
            Some(nm::Primary::Wired) => NetState::Wired,
            Some(nm::Primary::Wifi(s)) => NetState::Wifi(s),
            Some(nm::Primary::Other(n)) => NetState::Other(n),
        }
    }
}

pub const PROGRAM: &str = "rot-shell";

/// The battery module on the shared system-bus connection.
pub async fn battery(conn: &Connection, tx: &Tx) -> Result<(), String> {
    upower::watch_battery(conn, PROGRAM, "battery module", |b| {
        tx.send(Msg::Battery(b))
    })
    .await
}

/// The network module on the shared system-bus connection.
pub async fn network(conn: &Connection, tx: &Tx) -> Result<(), String> {
    nm::watch_primary(conn, PROGRAM, "network module", |p| {
        tx.send(Msg::Network(p.into()))
    })
    .await
}

/// The default sink's volume, read off the UI thread; the module hides
/// while it cannot be read and returns by itself.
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

/// Keep `pactl subscribe` running; every relevant event re-reads.
pub async fn pactl(vol: Reader) {
    audio::subscribe(
        PROGRAM,
        "volume live updates",
        || vol.refresh(),
        audio::sink_event,
    )
    .await;
}

/// What a volume click or scroll runs (`wpctl` arguments).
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

/// Run `wpctl` with `args` off the UI thread, then re-read the volume.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_commands_cap_and_step() {
        assert_eq!(
            volume_args(VolumeAction::Up, 2, 150),
            ["set-volume", "-l", "1.50", "@DEFAULT_AUDIO_SINK@", "2%+"]
        );
        assert_eq!(
            volume_args(VolumeAction::Down, 5, 150),
            ["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]
        );
        assert_eq!(
            volume_args(VolumeAction::ToggleMute, 2, 150),
            ["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]
        );
    }

    #[test]
    fn primary_connections_map_to_module_states() {
        assert_eq!(NetState::from(None), NetState::Unavailable);
        assert_eq!(
            NetState::from(Some(nm::Primary::Wifi(70))),
            NetState::Wifi(70)
        );
    }
}
