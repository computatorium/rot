//! Backends of the bar modules: UPower and NetworkManager over D-Bus
//! (signal-driven, on the shared system-bus connection, see `bus`) and
//! PipeWire volume through `pactl subscribe` + `wpctl`. Everything waits
//! on its event source and reports through rot-ui's `Waker`.
//!
//! Every backend survives its service going away or not being there yet:
//! a lost connection or ended stream is retried with capped exponential
//! backoff (`rot_desktop::backend::Backoff`, 1 s to 30 s, reset once the
//! backend works), D-Bus services are waited for through `NameOwnerChanged`
//! instead of polling, the module hides while the backend is down and
//! comes back when it returns, and one line is logged per state change,
//! not per retry. `pactl` has no bus to watch, so a missing or ended
//! `pactl subscribe` is the one place that retries on the backoff clock;
//! it is read asynchronously on the D-Bus worker thread (no thread of its
//! own).

use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::StreamExt;
use futures_lite::io::{AsyncBufReadExt, BufReader};
use rot_desktop::abus::{self, uncached, watch};
pub use rot_desktop::audio::Vol;
use rot_desktop::audio::get_volume;
use rot_desktop::backend::{Backoff, Reporter};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::Waker;
use zbus::{Connection, Proxy};

use crate::Msg;
use crate::tray::Tx;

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

pub const PROGRAM: &str = "rot-shell";
const SINK: &str = "@DEFAULT_AUDIO_SINK@";

// ── battery ─────────────────────────────────────────────────────────────

const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

/// The battery module on the shared system-bus connection.
pub async fn battery(conn: &Connection, tx: &Tx) -> Result<(), String> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(UPOWER)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path(DISPLAY_DEVICE))
        .map_err(|e| e.to_string())?
        .build();
    let mut rep = Reporter::new(PROGRAM, "battery module");
    watch(
        conn,
        &mut rep,
        UPOWER,
        vec![rule],
        async |conn: &Connection| {
            let dev = uncached(
                conn,
                UPOWER,
                DISPLAY_DEVICE,
                "org.freedesktop.UPower.Device",
            )
            .await
            .map_err(|e| e.to_string())?;
            read_battery(&dev).await.map_err(|e| e.to_string())
        },
        |b| tx.send(Msg::Battery(b.flatten())),
    )
    .await
}

async fn read_battery(dev: &Proxy<'_>) -> zbus::Result<Option<Battery>> {
    if !dev.get_property::<bool>("IsPresent").await? {
        return Ok(None);
    }
    let pct: f64 = dev.get_property("Percentage").await?;
    let state: u32 = dev.get_property("State").await?;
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

/// The network module on the shared system-bus connection.
pub async fn network(conn: &Connection, tx: &Tx) -> Result<(), String> {
    // Every property change below NetworkManager's path: the primary
    // connection, active connections and the access point's strength.
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path_namespace(NM_PATH))
        .map_err(|e| e.to_string())?
        .build();
    let mut rep = Reporter::new(PROGRAM, "network module");
    watch(
        conn,
        &mut rep,
        NM,
        vec![rule],
        async |conn: &Connection| read_net(conn).await.map_err(|e| e.to_string()),
        |n| tx.send(Msg::Network(n.unwrap_or(NetState::Unavailable))),
    )
    .await
}

async fn nm_proxy<'a>(conn: &Connection, path: &'a str, iface: &'a str) -> zbus::Result<Proxy<'a>> {
    uncached(conn, NM, path, iface).await
}

async fn read_net(conn: &Connection) -> zbus::Result<NetState> {
    let nm = nm_proxy(conn, NM_PATH, "org.freedesktop.NetworkManager").await?;
    let primary: zbus::zvariant::OwnedObjectPath = nm.get_property("PrimaryConnection").await?;
    if primary.as_str() == "/" {
        return Ok(NetState::Offline);
    }
    let active = nm_proxy(
        conn,
        primary.as_str(),
        "org.freedesktop.NetworkManager.Connection.Active",
    )
    .await?;
    let ty: String = active.get_property("Type").await?;
    Ok(match ty.as_str() {
        "802-3-ethernet" => NetState::Wired,
        "802-11-wireless" => {
            let devices: Vec<zbus::zvariant::OwnedObjectPath> =
                active.get_property("Devices").await?;
            let mut strength = None;
            for d in &devices {
                let w = nm_proxy(
                    conn,
                    d.as_str(),
                    "org.freedesktop.NetworkManager.Device.Wireless",
                )
                .await?;
                let Ok(ap) = w
                    .get_property::<zbus::zvariant::OwnedObjectPath>("ActiveAccessPoint")
                    .await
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
                )
                .await?;
                strength = ap.get_property::<u8>("Strength").await.ok();
                break;
            }
            NetState::Wifi(strength.unwrap_or(0).min(100))
        }
        _ => NetState::Other(
            active
                .get_property::<String>("Id")
                .await
                .unwrap_or_else(|_| ty.clone()),
        ),
    })
}

// ── volume ──────────────────────────────────────────────────────────────

/// Does a `pactl subscribe` line concern the output volume?
pub fn volume_event(line: &str) -> bool {
    line.contains(" on sink ") || line.contains(" on server")
}

/// Reads the default sink off the calling thread and tells the UI when it
/// changed (including "gone": the module hides, and returns by itself).
#[derive(Clone)]
pub struct Volume {
    kick: mpsc::Sender<()>,
}

impl Volume {
    /// Start the one reader thread; it ends when the last handle is gone.
    pub fn new(tx: Waker) -> Volume {
        let (kick, kicked) = mpsc::channel::<()>();
        thread::spawn(move || {
            let mut last: Option<Option<Vol>> = None;
            // A burst of kicks coalesces into one read (`wpctl` can take a
            // moment).
            while kicked.recv().is_ok() {
                while kicked.try_recv().is_ok() {}
                let cur = get_volume(SINK);
                if last.as_ref() == Some(&cur) {
                    continue;
                }
                match (&last, &cur) {
                    (None | Some(Some(_)), None) => {
                        eprintln!(
                            "rot-shell: volume module hidden: wpctl cannot read the default sink"
                        )
                    }
                    (Some(None), Some(_)) => {
                        eprintln!("rot-shell: volume module back: sound server available");
                    }
                    _ => {}
                }
                let _ = tx.send(Msg::Volume(cur.clone()));
                last = Some(cur);
            }
        });
        Volume { kick }
    }

    /// Ask for a read; never blocks and never spawns.
    pub fn refresh(&self) {
        let _ = self.kick.send(());
    }
}

/// Kills and reaps the child when dropped.
struct Reap(Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `pactl subscribe` until it ends: one read per relevant line.
async fn pactl_once(vol: &Volume, rep: &mut Reporter) -> Result<(), String> {
    let pactl = rot_sys::tools::find("pactl").ok_or("pactl not found")?;
    let mut child = Command::new(pactl)
        .arg("subscribe")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("pactl subscribe failed ({e})"))?;
    let out = child.stdout.take().ok_or("pactl has no stdout")?;
    let _reap = Reap(child);
    let out = async_io::Async::new(out).map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(out).lines();
    let started = Instant::now();
    let mut seen = false;
    while let Some(line) = lines.next().await {
        let Ok(line) = line else { break };
        if !seen {
            seen = true;
            rep.up();
        }
        if volume_event(&line) {
            vol.refresh();
        }
    }
    if started.elapsed() >= Duration::from_secs(3) {
        rep.up();
    }
    Err("pactl subscribe ended".into())
}

/// Keep `pactl subscribe` running, retried on the backoff clock; every
/// (re)start and every end triggers a read so the module hides while the
/// sound server is down and reappears when it is back.
pub async fn pactl(vol: Volume) {
    let mut rep = Reporter::new(PROGRAM, "volume live updates");
    let mut backoff = Backoff::new();
    loop {
        vol.refresh();
        let started = Instant::now();
        let why = pactl_once(&vol, &mut rep).await.err().unwrap_or_default();
        if started.elapsed() >= Duration::from_secs(3) {
            backoff.reset();
        }
        rep.down(&format!("{why}; retrying"));
        vol.refresh();
        abus::sleep(backoff.next_delay()).await;
    }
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
pub fn run_wpctl(args: Vec<String>, vol: Option<Volume>) {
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
