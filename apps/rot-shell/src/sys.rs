//! Backends of the bar modules: UPower and NetworkManager over D-Bus
//! (signal-driven, blocking zbus on worker threads) and PipeWire volume
//! through `pactl subscribe` + `wpctl`. Every worker blocks on its event
//! source and reports through rot-ui's `Waker`.
//!
//! Every backend survives its service going away or not being there yet:
//! a lost connection or ended stream is retried with capped exponential
//! backoff ([`Backoff`], 1 s to 30 s, reset once the backend works), D-Bus
//! services are waited for through `NameOwnerChanged` instead of polling,
//! the module hides while the backend is down and comes back when it
//! returns, and one line is logged per state change, not per retry.
//! `pactl` has no bus to watch, so a missing or ended `pactl subscribe` is
//! the one place that retries on the backoff clock.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vol {
    pub percent: u16,
    pub muted: bool,
}

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

// ── retry ───────────────────────────────────────────────────────────────

/// Capped exponential delay between attempts: 1 s, 2 s, 4 s … 30 s.
#[derive(Clone, Debug)]
pub struct Backoff {
    next: Duration,
}

impl Backoff {
    pub const MIN: Duration = Duration::from_secs(1);
    pub const MAX: Duration = Duration::from_secs(30);

    pub fn new() -> Backoff {
        Backoff { next: Backoff::MIN }
    }

    /// The delay before the next attempt (the one after is longer).
    pub fn next_delay(&mut self) -> Duration {
        let d = self.next;
        self.next = (self.next * 2).min(Backoff::MAX);
        d
    }

    /// The backend worked: start again from the shortest delay.
    pub fn reset(&mut self) {
        self.next = Backoff::MIN;
    }
}

/// Tracks whether a backend is up, logging each change once.
pub struct Reporter {
    label: &'static str,
    up: Option<bool>,
    backoff: Backoff,
}

impl Reporter {
    fn new(label: &'static str) -> Reporter {
        Reporter {
            label,
            up: None,
            backoff: Backoff::new(),
        }
    }

    /// The backend works.
    fn up(&mut self) {
        self.backoff.reset();
        if self.up == Some(false) {
            eprintln!("rot-shell: {} module back: backend available", self.label);
        }
        self.up = Some(true);
    }

    /// The backend is unavailable; logs only when that is news.
    fn down(&mut self, why: &str) {
        if self.up != Some(false) {
            eprintln!("rot-shell: {} module hidden: {why}", self.label);
        }
        self.up = Some(false);
    }
}

/// Run `attempt` until it returns `Ok` (the UI loop is gone). An `Err` ends
/// the attempt: `hide` empties the module and the next attempt follows
/// after the backoff delay.
fn supervise(
    label: &'static str,
    mut hide: impl FnMut() -> bool,
    mut attempt: impl FnMut(&mut Reporter) -> Result<(), String>,
) {
    let mut rep = Reporter::new(label);
    loop {
        match attempt(&mut rep) {
            Ok(()) => return,
            Err(why) => {
                rep.down(&format!("{why}; retrying"));
                if !hide() {
                    return;
                }
            }
        }
        thread::sleep(rep.backoff.next_delay());
    }
}

/// What the D-Bus watchers tell a backend loop.
enum Ev {
    /// A property changed.
    Changed,
    /// The service gained or lost its owner on the bus.
    Owner(bool),
    /// A watcher's stream ended: the connection is gone.
    Closed,
}

/// Forward signals matching `rule` as [`Ev::Changed`].
fn watch_rule(
    conn: &Connection,
    rule: zbus::MatchRule<'static>,
    tx: mpsc::Sender<Ev>,
) -> zbus::Result<()> {
    let it = zbus::blocking::MessageIterator::for_match_rule(rule, conn, None)?;
    thread::spawn(move || {
        for _ in it {
            if tx.send(Ev::Changed).is_err() {
                return;
            }
        }
        let _ = tx.send(Ev::Closed);
    });
    Ok(())
}

/// Report the current owner state of `name` and every change of it.
fn watch_owner(conn: &Connection, name: &'static str, tx: mpsc::Sender<Ev>) -> zbus::Result<()> {
    let dbus = zbus::blocking::fdo::DBusProxy::new(conn)?;
    let bus_name = zbus::names::BusName::try_from(name)?;
    let it = dbus.receive_name_owner_changed_with_args(&[(0, name)])?;
    // Subscribed first, so no change falls between the read and the stream.
    let _ = tx.send(Ev::Owner(dbus.name_has_owner(bus_name)?));
    thread::spawn(move || {
        for sig in it {
            let up = sig.args().is_ok_and(|a| a.new_owner().is_some());
            if tx.send(Ev::Owner(up)).is_err() {
                return;
            }
        }
        let _ = tx.send(Ev::Closed);
    });
    Ok(())
}

/// The part of a D-Bus backend that differs: what to subscribe to and how
/// to read the state (`None` hides the module).
fn dbus_backend<T: Clone + PartialEq>(
    rep: &mut Reporter,
    name: &'static str,
    rule: zbus::MatchRule<'static>,
    read: impl Fn(&Connection) -> Result<T, String>,
    send: impl Fn(Option<T>) -> bool,
) -> Result<(), String> {
    let conn = Connection::system().map_err(|e| format!("system bus unavailable ({e})"))?;
    let (tx, rx) = mpsc::channel();
    watch_owner(&conn, name, tx.clone()).map_err(|e| format!("{name}: {e}"))?;
    watch_rule(&conn, rule, tx).map_err(|e| format!("{name}: {e}"))?;
    let mut owned = false;
    let mut last: Option<Option<T>> = None;
    loop {
        let cur = if owned {
            match read(&conn) {
                Ok(v) => {
                    rep.up();
                    Some(v)
                }
                Err(e) => {
                    rep.down(&format!("{name} unusable ({e}); waiting for a change"));
                    None
                }
            }
        } else {
            rep.down(&format!("{name} is not running; waiting for it"));
            None
        };
        if last.as_ref() != Some(&cur) {
            if !send(cur.clone()) {
                return Ok(());
            }
            last = Some(cur);
        }
        match rx.recv() {
            Ok(Ev::Owner(o)) => owned = o,
            Ok(Ev::Changed) => {}
            Ok(Ev::Closed) | Err(_) => return Err("D-Bus connection closed".into()),
        }
    }
}

// ── battery ─────────────────────────────────────────────────────────────

const UPOWER: &str = "org.freedesktop.UPower";
const DISPLAY_DEVICE: &str = "/org/freedesktop/UPower/devices/DisplayDevice";

pub fn spawn_battery(tx: Waker) {
    thread::spawn(move || {
        let hide = || tx.send(Msg::Battery(None));
        supervise("battery", hide, |rep| {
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
        supervise("network", hide, |rep| {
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
        let again = reader.clone();
        supervise(
            "volume live updates",
            // Hiding is the reader's job: ask it to look again.
            move || again.send(()).is_ok(),
            |rep| {
                reader
                    .send(())
                    .map_err(|_| "the shell is gone".to_string())?;
                if rot_sys::tools::find("pactl").is_none() {
                    return Err("pactl not found".into());
                }
                let cmd = Cmd::tool("pactl")
                    .map_err(|e| e.to_string())?
                    .arg("subscribe");
                let started = Instant::now();
                let mut seen = false;
                let r = cmd.stream(&CancelToken::new(), |_, line| {
                    if !seen {
                        seen = true;
                        rep.up();
                    }
                    if volume_event(line) {
                        let _ = reader.send(());
                    }
                });
                if started.elapsed() >= Duration::from_secs(3) {
                    rep.up();
                }
                match r {
                    Ok(_) => Err("pactl subscribe ended".into()),
                    Err(e) => Err(format!("pactl subscribe failed ({e:#})")),
                }
            },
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
    fn backoff_doubles_to_a_cap_and_resets() {
        let mut b = Backoff::new();
        let secs: Vec<u64> = (0..8).map(|_| b.next_delay().as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 30, 30, 30]);
        b.reset();
        assert_eq!(b.next_delay(), Backoff::MIN);
        assert_eq!(b.next_delay().as_secs(), 2);
    }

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
