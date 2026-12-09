//! Desktop notifications (`org.freedesktop.Notifications`) for programs
//! with or without a window: problem reports (`file: key: message`) and
//! notifications with actions (Clock alarms and timers, Calendar
//! reminders) whose answer the sender waits for.
//!
//! Every call blocks until the server answered (it is local) on a session
//! bus connection of its own, so call from a worker thread, never from
//! `event`/`message` of a UI.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_lite::{Stream, StreamExt, future};
use zbus::zvariant::Value;
use zbus::{Connection, MatchRule, MessageStream};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// The `urgency` hint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    /// Stays until dismissed (alarms).
    Critical,
}

impl Urgency {
    fn hint(self) -> u8 {
        match self {
            Urgency::Low => 0,
            Urgency::Normal => 1,
            Urgency::Critical => 2,
        }
    }
}

/// A notification to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// Application name (`Rot Clock`).
    pub app: String,
    pub summary: String,
    pub body: String,
    /// Icon name or file path; empty for none.
    pub icon: String,
    /// `(key, label)` buttons; the key is what [`wait_action`] returns.
    /// A key `default` is what a click on the notification itself invokes.
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    /// Keep the notification after an action was invoked (the `resident`
    /// hint); the sender closes it with [`close`].
    pub resident: bool,
    /// Milliseconds; 0 = never expire, -1 = the server's default.
    pub timeout_ms: i32,
}

impl Notification {
    pub fn new(app: &str, summary: &str) -> Notification {
        Notification {
            app: app.to_owned(),
            summary: summary.to_owned(),
            body: String::new(),
            icon: String::new(),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            resident: false,
            timeout_ms: -1,
        }
    }

    pub fn body(mut self, body: &str) -> Notification {
        self.body = body.to_owned();
        self
    }

    pub fn icon(mut self, icon: &str) -> Notification {
        self.icon = icon.to_owned();
        self
    }

    pub fn action(mut self, key: &str, label: &str) -> Notification {
        self.actions.push((key.to_owned(), label.to_owned()));
        self
    }

    pub fn urgency(mut self, u: Urgency) -> Notification {
        self.urgency = u;
        self
    }

    pub fn resident(mut self, on: bool) -> Notification {
        self.resident = on;
        self
    }

    pub fn timeout_ms(mut self, ms: i32) -> Notification {
        self.timeout_ms = ms;
        self
    }

    /// The flat `[key, label, key, label, …]` list of the `Notify` call.
    fn flat_actions(&self) -> Vec<&str> {
        self.actions
            .iter()
            .flat_map(|(k, l)| [k.as_str(), l.as_str()])
            .collect()
    }

    fn hints(&self) -> HashMap<&'static str, Value<'static>> {
        let mut h = HashMap::new();
        h.insert("urgency", Value::U8(self.urgency.hint()));
        if self.resident {
            h.insert("resident", Value::Bool(true));
        }
        h
    }
}

/// What the server says about a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Signal {
    Action(u32, String),
    Closed(u32),
}

type Signals = std::pin::Pin<Box<dyn Stream<Item = Signal>>>;

async fn session() -> Result<Connection> {
    Connection::session()
        .await
        .context("connecting to the session bus")
}

async fn notify(conn: &Connection, n: &Notification) -> Result<u32> {
    let reply = conn
        .call_method(
            Some(NAME),
            PATH,
            Some(NAME),
            "Notify",
            &(
                n.app.as_str(),
                0u32,
                n.icon.as_str(),
                n.summary.as_str(),
                n.body.as_str(),
                n.flat_actions(),
                n.hints(),
                n.timeout_ms,
            ),
        )
        .await
        .context("sending the notification (is a notification server running?)")?;
    reply
        .body()
        .deserialize()
        .context("reading the notification id")
}

async fn close_on(conn: &Connection, id: u32) -> Result<()> {
    conn.call_method(Some(NAME), PATH, Some(NAME), "CloseNotification", &(id,))
        .await
        .context("closing the notification")?;
    Ok(())
}

/// The `ActionInvoked` and `NotificationClosed` signals, subscribed now.
async fn signals(conn: &Connection) -> Result<Signals> {
    let rule = |member: &'static str| -> Result<MatchRule<'static>> {
        Ok(MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(NAME)?
            .path(PATH)?
            .member(member)?
            .build())
    };
    let stream = |r| async move {
        MessageStream::for_match_rule(r, conn, None)
            .await
            .context("subscribing to notification signals")
    };
    let actions = stream(rule("ActionInvoked")?).await?.filter_map(|m| {
        let m = m.ok()?;
        let (id, key): (u32, String) = m.body().deserialize().ok()?;
        Some(Signal::Action(id, key))
    });
    let closed = stream(rule("NotificationClosed")?).await?.filter_map(|m| {
        let m = m.ok()?;
        let (id, _reason): (u32, u32) = m.body().deserialize().ok()?;
        Some(Signal::Closed(id))
    });
    Ok(Box::pin(actions.race(closed)))
}

/// The key of the first action invoked on `id`; `None` when it was closed
/// first or `timeout` passed.
async fn wait_for(mut sigs: Signals, id: u32, timeout: Duration) -> Result<Option<String>> {
    let events = async {
        while let Some(s) = sigs.next().await {
            match s {
                Signal::Action(i, key) if i == id => return Some(key),
                Signal::Closed(i) if i == id => return None,
                _ => {}
            }
        }
        None
    };
    let timer = async {
        async_io::Timer::after(timeout).await;
        None
    };
    Ok(future::or(events, timer).await)
}

/// Show a notification and return its id.
pub fn show(n: &Notification) -> Result<u32> {
    async_io::block_on(async { notify(&session().await?, n).await })
}

/// Close a notification (no error if it is already gone).
pub fn close(id: u32) -> Result<()> {
    async_io::block_on(async { close_on(&session().await?, id).await })
}

/// Wait up to `timeout` for the user to invoke an action on notification
/// `id`: `Some(key)`, or `None` when the notification was dismissed or
/// expired first, or the time ran out. Signals sent before this call are
/// missed; to catch a quick answer use [`show_and_wait`].
pub fn wait_action(id: u32, timeout: Duration) -> Result<Option<String>> {
    async_io::block_on(async {
        let conn = session().await?;
        let sigs = signals(&conn).await?;
        wait_for(sigs, id, timeout).await
    })
}

/// [`show`] then [`wait_action`] on one connection that listens before
/// the notification appears, so no answer is missed. Returns the id too.
pub fn show_and_wait(n: &Notification, timeout: Duration) -> Result<(u32, Option<String>)> {
    async_io::block_on(async {
        let conn = session().await?;
        let sigs = signals(&conn).await?;
        let id = notify(&conn, n).await?;
        Ok((id, wait_for(sigs, id, timeout).await?))
    })
}

/// Show a plain notification (summary and body); blocks until the server
/// answered. Returns the notification id.
pub fn send(app: &str, summary: &str, body: &str) -> Result<u32> {
    show(&Notification::new(app, summary).body(body))
}

/// Report a problem as a notification, or on stderr when no notification
/// server is reachable (one line either way).
pub fn problem(app: &str, summary: &str, body: &str) {
    if let Err(e) = send(app, summary, body) {
        eprintln!("{app}: {summary}: {body} ({e:#})");
    }
}

