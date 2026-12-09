//! Backends of the bar modules: UPower and NetworkManager over D-Bus
//! (signal-driven, blocking zbus on worker threads) and PipeWire volume
//! through `pactl subscribe` + `wpctl`. Every worker blocks on its event
//! source and reports through rot-ui's `Waker`.
//!
//! Every backend survives its service going away or not being there yet:
//! a lost connection or ended stream is retried with capped exponential
//! backoff (`rot_desktop::backend::Backoff`, 1 s to 30 s, reset once the backend works), D-Bus
//! services are waited for through `NameOwnerChanged` instead of polling,
//! the module hides while the backend is down and comes back when it
//! returns, and one line is logged per state change, not per retry.
//! `pactl` has no bus to watch, so a missing or ended `pactl subscribe` is
//! the one place that retries on the backoff clock.

use std::sync::mpsc;
use std::thread;

pub use rot_desktop::audio::Vol;
use rot_desktop::audio::get_volume;
use rot_desktop::backend::{dbus_backend, supervise, supervise_pactl, uncached};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::Waker;
use zbus::blocking::{Connection, Proxy};

use crate::Msg;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub full: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetState {
    /// No NetworkManager: the module hides.
    Unavailable,
    Offline,
    Wired,
    Wifi(u8),
    Other(String),
}

const PROGRAM: &str = "rot-shell";
const SINK: &str = "@DEFAULT_AUDIO_SINK@";

// ── battery ─────────────────────────────────────────────────────────────

const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

pub fn spawn_battery(tx: Waker) {
    thread::spawn(move || {
        let hide = || tx.send(Msg::Battery(None));
        supervise(PROGRAM, "battery module", hide, |rep| {
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .sender(UPOWER)
                .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
                .and_then(|b| b.member("PropertiesChanged"))
                .and_then(|b| b.path(DISPLAY_DEVICE))
                .map_err(|e| e.to_string())?
                .build();
            dbus_backend(
                rep,
                UPOWER,
                rule,
                |conn| {
                    let dev = Proxy::new(
                        conn,
                        UPOWER,
                        DISPLAY_DEVICE,
                        "org.freedesktop.UPower.Device",
                    )
                    .map_err(|e| e.to_string())?;
                    read_battery(&dev).map_err(|e| e.to_string())
                },
                |b| tx.send(Msg::Battery(b.flatten())),
            )
        });
    });
}

fn read_battery(dev: &Proxy<'_>) -> zbus::Result<Option<Battery>> {
    if !dev.get_property::<bool>("IsPresent")? {
        return Ok(None);
    }
    let pct: f64 = dev.get_property("Percentage")?;
    let state: u32 = dev.get_property("State")?;
    Ok(Some(Battery {
        percent: pct.round().clamp(0.0, 100.0) as u8,
        // UPower: 1 charging, 4 fully charged, 5 pending charge.
        charging: matches!(state, 1 | 5),
        full: state == 4,
    }))
}

// ── network ─────────────────────────────────────────────────────────────

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";

pub fn spawn_network(tx: Waker) {
    thread::spawn(move || {
        let hide = || tx.send(Msg::Network(NetState::Unavailable));
        supervise(PROGRAM, "network module", hide, |rep| {
            // Every property change below NetworkManager's path: the
            // primary connection, active connections and the access
            // point's strength.
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.DBus.Properties")
                .and_then(|b| b.member("PropertiesChanged"))
                .and_then(|b| b.path_namespace(NM_PATH))
                .map_err(|e| e.to_string())?
                .build();
            dbus_backend(
                rep,
                NM,
                rule,
                |conn| read_net(conn).map_err(|e| e.to_string()),
                |n| tx.send(Msg::Network(n.unwrap_or(NetState::Unavailable))),
            )
        });
    });
}

fn nm_proxy<'a>(conn: &Connection, path: &'a str, iface: &'a str) -> zbus::Result<Proxy<'a>> {
    uncached(conn, NM, path, iface)
}

fn read_net(conn: &Connection) -> zbus::Result<NetState> {
    let nm = nm_proxy(conn, NM_PATH, "org.freedesktop.NetworkManager")?;
    let primary: zbus::zvariant::OwnedObjectPath = nm.get_property("PrimaryConnection")?;
    if primary.as_str() == "/" {
        return Ok(NetState::Offline);
    }
    let active = nm_proxy(
        conn,
        primary.as_str(),
        "org.freedesktop.NetworkManager.Connection.Active",
    )?;
    let ty: String = active.get_property("Type")?;
    Ok(match ty.as_str() {
        "802-3-ethernet" => NetState::Wired,
        "802-11-wireless" => {
            let devices: Vec<zbus::zvariant::OwnedObjectPath> = active.get_property("Devices")?;
            let mut strength = None;
            for d in &devices {
                let w = nm_proxy(
                    conn,
                    d.as_str(),
                    "org.freedesktop.NetworkManager.Device.Wireless",
                )?;
                let Ok(ap) = w.get_property::<zbus::zvariant::OwnedObjectPath>("ActiveAccessPoint")
                else {
                    continue;
                };
                if ap.as_str() == "/" {
                    continue;
                }
                let ap = nm_proxy(
                    conn,
                    ap.as_str(),
                    "org.freedesktop.NetworkManager.AccessPoint",
                )?;
                strength = ap.get_property::<u8>("Strength").ok();
                break;
            }
            NetState::Wifi(strength.unwrap_or(0).min(100))
        }
        _ => NetState::Other(
            active
                .get_property::<String>("Id")
                .unwrap_or_else(|_| ty.clone()),
        ),
    })
}

// ── volume ──────────────────────────────────────────────────────────────

/// Does a `pactl subscribe` line concern the output volume?
pub fn volume_event(line: &str) -> bool {
    line.contains(" on sink ") || line.contains(" on server")
}

fn query_volume() -> Option<Vol> {
    get_volume(SINK)
}

/// Start the volume workers. Returns the handle the UI uses to request a
/// re-read after it changed the volume itself. The `pactl subscribe`
/// supervisor uses it too: every (re)start and every end triggers a read,
/// so the module hides while the sound server is down and reappears when
/// it is back.
pub fn spawn_volume(tx: Waker) -> Option<mpsc::Sender<()>> {
    let (kick, kicked) = mpsc::channel::<()>();
    thread::spawn(move || {
        let mut last: Option<Option<Vol>> = None;
        loop {
            let cur = query_volume();
            if last.as_ref() != Some(&cur) {
                match (&last, &cur) {
                    (None | Some(Some(_)), None) => eprintln!(
                        "rot-shell: volume module hidden: wpctl cannot read the default sink"
                    ),
                    (Some(None), Some(_)) => {
                        eprintln!("rot-shell: volume module back: sound server available");
                    }
                    _ => {}
                }
                if !tx.send(Msg::Volume(cur.clone())) {
                    return;
                }
                last = Some(cur);
            }
            // Block for the next event; collapse a burst into one query.
            if kicked.recv().is_err() {
                return;
            }
            while kicked.try_recv().is_ok() {}
        }
    });
    let reader = kick.clone();
    thread::spawn(move || {
        supervise_pactl(
            PROGRAM,
            "volume live updates",
            move || reader.send(()).is_ok(),
            volume_event,
        );
    });
    Some(kick)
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

/// Run `wpctl` with `args` off the UI thread, then ask for a re-read.
pub fn run_wpctl(args: Vec<String>, kick: Option<mpsc::Sender<()>>) {
    thread::spawn(move || {
        let Ok(cmd) = Cmd::tool("wpctl") else { return };
        match cmd.args(&args).capture(&CancelToken::new()) {
            Ok(f) if !f.success() => {
                eprintln!("rot-shell: {}", f.describe_failure("wpctl"));
            }
            Err(e) => eprintln!("rot-shell: wpctl: {e:#}"),
            Ok(_) => {}
        }
        if let Some(k) = kick {
            let _ = k.send(());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_sink_and_server_events_trigger_a_query() {
        assert!(volume_event("Event 'change' on sink #52"));
        assert!(volume_event("Event 'change' on server #0"));
        assert!(!volume_event("Event 'change' on source #3"));
        assert!(!volume_event("Event 'new' on client #9"));
    }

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
}
