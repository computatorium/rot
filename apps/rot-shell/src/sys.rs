//! Backends of the bar modules: UPower and NetworkManager over D-Bus
//! (signal-driven, blocking zbus on worker threads) and PipeWire volume
//! through `pactl subscribe` + `wpctl`. Every worker blocks on its event
//! source and reports through the loop's channel; nothing polls.

use std::sync::mpsc;
use std::thread;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use smithay_client_toolkit::reexports::calloop::channel::Sender;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vol {
    pub percent: u16,
    pub muted: bool,
}

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

// ── battery ─────────────────────────────────────────────────────────────

const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

pub fn spawn_battery(tx: Sender<Msg>) {
    thread::spawn(move || {
        if let Err(e) = battery_loop(&tx) {
            eprintln!("rot-shell: battery module hidden: UPower unavailable ({e})");
            let _ = tx.send(Msg::Battery(None));
        }
    });
}

fn battery_loop(tx: &Sender<Msg>) -> zbus::Result<()> {
    let conn = Connection::system()?;
    let dev = zbus::blocking::Proxy::new(
        &conn,
        UPOWER,
        DISPLAY_DEVICE,
        "org.freedesktop.UPower.Device",
    )?;
    let props = zbus::blocking::fdo::PropertiesProxy::builder(&conn)
        .destination(UPOWER)?
        .path(DISPLAY_DEVICE)?
        .build()?;
    // Subscribe before the first read so no change is missed.
    let mut changes = props.receive_properties_changed()?;
    let mut last: Option<Option<Battery>> = None;
    loop {
        let cur = read_battery(&dev)?;
        if last.as_ref() != Some(&cur) {
            if tx.send(Msg::Battery(cur.clone())).is_err() {
                return Ok(());
            }
            last = Some(cur);
        }
        if changes.next().is_none() {
            return Err(zbus::Error::Failure("UPower signal stream ended".into()));
        }
    }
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

pub fn spawn_network(tx: Sender<Msg>) {
    thread::spawn(move || {
        if let Err(e) = network_loop(&tx) {
            eprintln!("rot-shell: network module hidden: NetworkManager unavailable ({e})");
            let _ = tx.send(Msg::Network(NetState::Unavailable));
        }
    });
}

fn network_loop(tx: &Sender<Msg>) -> zbus::Result<()> {
    let conn = Connection::system()?;
    // Every property change below NetworkManager's path: the primary
    // connection, active connections and the access point's strength.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .path_namespace(NM_PATH)?
        .build();
    let mut events = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, None)?;
    let mut last: Option<NetState> = None;
    // The first read decides whether NetworkManager exists at all.
    let mut cur = read_net(&conn)?;
    loop {
        if last.as_ref() != Some(&cur) {
            if tx.send(Msg::Network(cur.clone())).is_err() {
                return Ok(());
            }
            last = Some(cur);
        }
        if events.next().is_none() {
            return Err(zbus::Error::Failure("D-Bus connection closed".into()));
        }
        cur = read_net(&conn).unwrap_or(NetState::Unavailable);
    }
}

fn uncached<'a>(conn: &Connection, path: &'a str, iface: &'a str) -> zbus::Result<Proxy<'a>> {
    zbus::blocking::proxy::Builder::new(conn)
        .destination(NM)?
        .path(path)?
        .interface(iface)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
}

fn read_net(conn: &Connection) -> zbus::Result<NetState> {
    let nm = uncached(conn, NM_PATH, "org.freedesktop.NetworkManager")?;
    let primary: zbus::zvariant::OwnedObjectPath = nm.get_property("PrimaryConnection")?;
    if primary.as_str() == "/" {
        return Ok(NetState::Offline);
    }
    let active = uncached(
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
                let w = uncached(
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
                let ap = uncached(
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

/// `wpctl get-volume` output: `Volume: 0.45` or `Volume: 0.45 [MUTED]`.
pub fn parse_wpctl(out: &str) -> Option<Vol> {
    let rest = out.trim().strip_prefix("Volume:")?.trim();
    let mut it = rest.split_whitespace();
    let v: f64 = it.next()?.parse().ok()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    Some(Vol {
        percent: (v * 100.0).round().min(1000.0) as u16,
        muted: it.any(|w| w == "[MUTED]"),
    })
}

/// Does a `pactl subscribe` line concern the output volume?
pub fn volume_event(line: &str) -> bool {
    line.contains(" on sink ") || line.contains(" on server")
}

fn query_volume() -> Option<Vol> {
    let out = Cmd::tool("wpctl")
        .ok()?
        .args(["get-volume", SINK])
        .capture(&CancelToken::new())
        .ok()?;
    out.success().then(|| parse_wpctl(&out.stdout_str()))?
}

/// Start the volume workers. Returns a handle the UI uses to request a
/// re-read after it changed the volume itself.
pub fn spawn_volume(tx: Sender<Msg>) -> Option<mpsc::Sender<()>> {
    if rot_sys::tools::find("wpctl").is_none() {
        eprintln!("rot-shell: volume module hidden: wpctl (wireplumber) not found");
        let _ = tx.send(Msg::Volume(None));
        return None;
    }
    let (kick, kicked) = mpsc::channel::<()>();
    let reader = kick.clone();
    let tx2 = tx.clone();
    thread::spawn(move || {
        let mut last: Option<Option<Vol>> = None;
        loop {
            let cur = query_volume();
            if last.as_ref() != Some(&cur) {
                if tx2.send(Msg::Volume(cur.clone())).is_err() {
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
    thread::spawn(move || {
        if rot_sys::tools::find("pactl").is_none() {
            eprintln!("rot-shell: volume: pactl not found, no live updates");
            return;
        }
        let Ok(cmd) = Cmd::tool("pactl") else { return };
        let cmd = cmd.arg("subscribe");
        let r = cmd.stream(&CancelToken::new(), |_, line| {
            if volume_event(line) {
                let _ = reader.send(());
            }
        });
        if let Err(e) = r {
            eprintln!("rot-shell: volume: pactl subscribe failed ({e:#}), no live updates");
        } else {
            eprintln!("rot-shell: volume: pactl subscribe ended, no more live updates");
        }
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
    fn wpctl_output_parses() {
        assert_eq!(
            parse_wpctl("Volume: 0.45\n"),
            Some(Vol {
                percent: 45,
                muted: false
            })
        );
        assert_eq!(
            parse_wpctl("Volume: 1.20 [MUTED]\n"),
            Some(Vol {
                percent: 120,
                muted: true
            })
        );
        assert_eq!(parse_wpctl("Volume: abc"), None);
        assert_eq!(parse_wpctl(""), None);
        assert_eq!(parse_wpctl("Volume: -1"), None);
    }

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
