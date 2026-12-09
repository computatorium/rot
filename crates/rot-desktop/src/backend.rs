//! Resilient backends: every worker survives its service going away or not
//! being there yet. A lost connection or ended stream is retried with
//! capped exponential backoff ([`Backoff`], 1 s to 30 s, reset once the
//! backend works), D-Bus services are waited for through
//! `NameOwnerChanged` instead of polling, and one line is logged per state
//! change, not per retry. `pactl` has no bus to watch, so a missing or
//! ended `pactl subscribe` is the one place that retries on the backoff
//! clock ([`supervise_pactl`]).

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use zbus::blocking::{Connection, Proxy};

/// Capped exponential delay between attempts: 1 s, 2 s, 4 s … 30 s.
#[derive(Clone, Debug)]
pub struct Backoff {
    next: Duration,
}

impl Default for Backoff {
    fn default() -> Backoff {
        Backoff::new()
    }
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
    program: &'static str,
    label: &'static str,
    up: Option<bool>,
    backoff: Backoff,
}

impl Reporter {
    pub fn new(program: &'static str, label: &'static str) -> Reporter {
        Reporter {
            program,
            label,
            up: None,
            backoff: Backoff::new(),
        }
    }

    /// The backend works.
    pub fn up(&mut self) {
        self.backoff.reset();
        if self.up == Some(false) {
            eprintln!("{}: {} back: backend available", self.program, self.label);
        }
        self.up = Some(true);
    }

    /// The backend is unavailable; logs only when that is news.
    pub fn down(&mut self, why: &str) {
        if self.up != Some(false) {
            eprintln!("{}: {} unavailable: {why}", self.program, self.label);
        }
        self.up = Some(false);
    }
}

/// Run `attempt` until it returns `Ok` (the UI loop is gone). An `Err` ends
/// the attempt: `hide` empties the module or page (false: nobody listens,
/// stop) and the next attempt follows after the backoff delay.
pub fn supervise(
    program: &'static str,
    label: &'static str,
    mut hide: impl FnMut() -> bool,
    mut attempt: impl FnMut(&mut Reporter) -> Result<(), String>,
) {
    let mut rep = Reporter::new(program, label);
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
pub enum Ev {
    /// A property changed.
    Changed,
    /// The service gained or lost its owner on the bus.
    Owner(bool),
    /// A watcher's stream ended: the connection is gone.
    Closed,
}

/// Forward signals matching `rule` as [`Ev::Changed`].
pub fn watch_rule(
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
pub fn watch_owner(
    conn: &Connection,
    name: &'static str,
    tx: mpsc::Sender<Ev>,
) -> zbus::Result<()> {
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
/// to read the state (`None` hides the module). `send` returns false once
/// nobody listens.
pub fn dbus_backend<T: Clone + PartialEq>(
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
        // A burst of signals (strength changes, scans) is one read.
        while let Ok(ev) = rx.try_recv() {
            match ev {
                Ev::Owner(o) => owned = o,
                Ev::Changed => {}
                Ev::Closed => return Err("D-Bus connection closed".into()),
            }
        }
    }
}

/// A proxy that reads every property from the bus (no cache).
pub fn uncached<'a>(
    conn: &Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    zbus::blocking::proxy::Builder::new(conn)
        .destination(dest)?
        .path(path)?
        .interface(iface)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
}

/// Run `pactl subscribe` and call `kick` once at every (re)start and end
/// and for every event line `relevant` accepts; `kick` returns false once
/// nobody listens. Retried on the backoff clock.
pub fn supervise_pactl(
    program: &'static str,
    label: &'static str,
    kick: impl Fn() -> bool,
    relevant: impl Fn(&str) -> bool,
) {
    supervise(
        program,
        label,
        // Hiding is the reader's job: ask it to look again.
        &kick,
        |rep| {
            if !kick() {
                return Err("the program is gone".to_string());
            }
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
                if relevant(line) {
                    let _ = kick();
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
}
