//! Async D-Bus plumbing for a program with several D-Bus backends: one
//! connection per bus, no thread per connection.
//!
//! A zbus connection normally runs its own executor thread. Here the
//! connections are built with `internal_executor(false)` and their
//! executors are run by the caller's thread inside [`supervise_bus`], so a
//! whole program's D-Bus work (any number of services on a bus, plus
//! anything it spawns on `conn.executor()`) costs the one thread that
//! calls `async_io::block_on`.
//!
//! The recovery semantics: capped
//! exponential [`Backoff`], one log line per state change, services waited
//! for through `NameOwnerChanged`.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use futures_lite::{Stream, StreamExt, future};
use zbus::Connection;
use zbus::connection::Builder;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

use crate::backend::{Backoff, Reporter};

/// Sleep without a thread (the async-io reactor wakes the task).
pub async fn sleep(d: Duration) {
    async_io::Timer::after(d).await;
}

/// A connection to the system or session bus with no executor thread: its
/// executor runs only while somebody awaits `conn.executor().run(..)`.
pub async fn connect(
    system: bool,
    setup: impl FnOnce(Builder<'static>) -> zbus::Result<Builder<'static>>,
) -> zbus::Result<Connection> {
    let b = if system {
        Builder::system()?
    } else {
        Builder::session()?
    };
    setup(b.internal_executor(false))?.build().await
}

/// How long a connection must have lived for the next failure to start
/// again from the shortest backoff delay.
const STABLE: Duration = Duration::from_secs(3);

/// Keep one connection to a bus alive. `setup` prepares each new
/// connection (objects to serve); `on_conn` is told about every
/// connection and every loss (`false`: nobody listens, stop); `body` runs
/// the services on a connection, with the connection's executor driven
/// meanwhile, and returns `Err` when the connection is gone (`Ok`: stop).
pub async fn supervise_bus<Fut>(
    program: &'static str,
    label: &'static str,
    system: bool,
    mut setup: impl FnMut(Builder<'static>) -> zbus::Result<Builder<'static>>,
    mut on_conn: impl FnMut(Option<&Connection>) -> bool,
    mut body: impl FnMut(Connection) -> Fut,
) where
    Fut: Future<Output = Result<(), String>>,
{
    let mut rep = Reporter::new(program, label);
    let mut backoff = Backoff::new();
    loop {
        let started = Instant::now();
        let why = match connect(system, &mut setup).await {
            Err(e) => format!("{e}"),
            Ok(conn) => {
                rep.up();
                if !on_conn(Some(&conn)) {
                    return;
                }
                let r = future::or(body(conn.clone()), drive(&conn)).await;
                match r {
                    Ok(()) => return,
                    Err(e) => e,
                }
            }
        };
        if started.elapsed() >= STABLE {
            backoff.reset();
        }
        rep.down(&format!("{why}; retrying"));
        if !on_conn(None) {
            return;
        }
        sleep(backoff.next_delay()).await;
    }
}

/// Run the connection's executor (its message reader and everything
/// spawned on it); never returns. Sleeps while there is nothing to run.
pub async fn drive(conn: &Connection) -> Result<(), String> {
    loop {
        conn.executor().tick().await;
    }
}

/// What the watchers of a service tell its loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ev {
    /// A watched signal arrived.
    Changed,
    /// The service gained or lost its owner on the bus.
    Owner(bool),
}

pub type EvStream<'a> = Pin<Box<dyn Stream<Item = Ev> + 'a>>;

/// The current owner state of `name`, then every change of it.
pub async fn owner_events<'a>(
    dbus: &'a zbus::fdo::DBusProxy<'a>,
    name: &'static str,
) -> zbus::Result<(bool, EvStream<'a>)> {
    let it = dbus
        .receive_name_owner_changed_with_args(&[(0, name)])
        .await?;
    // Subscribed first, so no change falls between the read and the stream.
    let owned = dbus
        .name_has_owner(zbus::names::BusName::try_from(name)?)
        .await?;
    let s = it.map(|sig| Ev::Owner(sig.args().is_ok_and(|a| a.new_owner().is_some())));
    Ok((owned, Box::pin(s)))
}

/// Signals matching `rule`, as [`Ev::Changed`].
pub async fn rule_events(
    conn: &Connection,
    rule: zbus::MatchRule<'static>,
) -> zbus::Result<EvStream<'static>> {
    let s = zbus::MessageStream::for_match_rule(rule, conn, None).await?;
    Ok(Box::pin(s.map(|_| Ev::Changed)))
}

/// A D-Bus backend loop for one service on a shared connection: reads the
/// state with `read` when the service is on the bus and whenever one of
/// `rules` matches (a burst is one read), tells `send` about every change
/// (`None`: the service is absent or unusable, hide the module; `send`
/// returns false once nobody listens). Returns `Err` when the connection
/// is gone.
pub async fn watch<T: Clone + PartialEq>(
    conn: &Connection,
    rep: &mut Reporter,
    name: &'static str,
    rules: Vec<zbus::MatchRule<'static>>,
    read: impl AsyncFn(&Connection) -> Result<T, String>,
    send: impl Fn(Option<T>) -> bool,
) -> Result<(), String> {
    let e = |e: zbus::Error| format!("{name}: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let (mut owned, mut events) = owner_events(&dbus, name).await.map_err(e)?;
    for r in rules {
        let more = rule_events(conn, r).await.map_err(e)?;
        events = Box::pin(events.race(more));
    }
    let mut last: Option<Option<T>> = None;
    loop {
        let cur = if owned {
            match read(conn).await {
                Ok(v) => {
                    rep.up();
                    Some(v)
                }
                Err(why) => {
                    rep.down(&format!("{name} unusable ({why}); waiting for a change"));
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
        let mut apply = |ev| {
            if let Ev::Owner(o) = ev {
                owned = o;
            }
        };
        match events.next().await {
            Some(ev) => apply(ev),
            None => return Err("D-Bus connection closed".into()),
        }
        // A burst of signals (strength changes, scans) is one read.
        while let Some(Some(ev)) = future::poll_once(events.next()).await {
            apply(ev);
        }
    }
}

/// A proxy that reads every property from the bus (no cache).
pub async fn uncached<'a>(
    conn: &Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> zbus::Result<zbus::Proxy<'a>> {
    zbus::proxy::Builder::new(conn)
        .destination(dest)?
        .path(path)?
        .interface(iface)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
}

/// A private session bus for tests (never the real session or system
/// bus): a `dbus-daemon` that is ended and reaped on drop.
pub struct PrivateBus {
    address: String,
    _daemon: rot_sys::process::Lines,
}

impl PrivateBus {
    /// Start a bus; `None` when `dbus-daemon` is not installed or does not
    /// report an address.
    pub fn start() -> Option<PrivateBus> {
        let mut daemon = Cmd::tool("dbus-daemon")
            .ok()?
            .args(["--session", "--nofork", "--print-address=1"])
            .spawn_lines(&CancelToken::new())
            .ok()?;
        let address = daemon.next_line()?.trim().to_string();
        Some(PrivateBus {
            address,
            _daemon: daemon,
        })
    }

    /// The bus address, for `zbus::connection::Builder::address`.
    pub fn address(&self) -> &str {
        &self.address
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    struct Hello;

    #[zbus::interface(name = "org.rot.Test")]
    impl Hello {
        fn hi(&self) -> String {
            "hi".into()
        }
    }

    async fn build(addr: &str, serve: bool) -> Connection {
        let mut b = Builder::address(addr).unwrap().internal_executor(false);
        if serve {
            b = b
                .serve_at("/hello", Hello)
                .unwrap()
                .name("org.rot.Test")
                .unwrap();
        }
        b.build().await.unwrap()
    }

    /// Two connections with a call, an owner watch and a spawned task, all
    /// on this thread: zbus starts no executor thread.
    #[test]
    fn connections_without_executor_threads_serve_and_call() {
        let Some(bus) = PrivateBus::start() else {
            return;
        };
        let addr = bus.address().to_string();
        let got = async_io::block_on(async {
            let server = build(&addr, true).await;
            let client = build(&addr, false).await;
            let scenario = async {
                let p = uncached(&client, "org.rot.Test", "/hello", "org.rot.Test")
                    .await
                    .unwrap();
                let r: String = p.call("Hi", &()).await.unwrap();
                let dbus = zbus::fdo::DBusProxy::new(&client).await.unwrap();
                let (owned, _) = owner_events(&dbus, "org.rot.Test").await.unwrap();
                assert!(owned);
                let n = client.executor().spawn(async { 5 }, "t").await.unwrap();
                assert_eq!((r.as_str(), n), ("hi", 5));
                Ok::<(), String>(())
            };
            future::or(scenario, future::or(drive(&server), drive(&client))).await
        });
        got.unwrap();
        let names: Vec<String> = std::fs::read_dir("/proc/self/task")
            .unwrap()
            .flatten()
            .filter_map(|t| rot_sys::fsutil::read_capped(&t.path().join("comm"), 1 << 20).ok())
            .collect();
        assert!(
            !names.iter().any(|n| n.starts_with("zbus")),
            "no zbus executor thread: {names:?}"
        );
    }
}
