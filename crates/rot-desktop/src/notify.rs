use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_lite::{Stream, StreamExt, future};
use zbus::zvariant::Value;
use zbus::{Connection, MatchRule, MessageStream};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Urgency {
    Low,
    #[default]
    Normal,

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub app: String,
    pub summary: String,
    pub body: String,

    pub icon: String,

    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,

    pub resident: bool,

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

#[derive(Clone, Debug, PartialEq, Eq)]
enum Signal {
    Action(u32, String),
    Closed(u32),
    ServerChanged,
}

type Signals = std::pin::Pin<Box<dyn Stream<Item = Signal>>>;

async fn session() -> Result<Connection> {
    crate::abus::session()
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

async fn signals(conn: &Connection) -> Result<Signals> {
    let bus = zbus::fdo::DBusProxy::new(conn)
        .await
        .context("connecting to the bus daemon")?;
    let changes = bus
        .receive_name_owner_changed_with_args(&[(0, NAME)])
        .await
        .context("watching the notification server")?
        .map(|_| Signal::ServerChanged);
    let owner = bus
        .get_name_owner(zbus::names::BusName::try_from(NAME)?)
        .await
        .context("finding the notification server (is one running?)")?;
    let rule = |member: &'static str| -> Result<MatchRule<'static>> {
        Ok(MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(owner.to_string())?
            .interface(NAME)?
            .path(PATH)?
            .member(member)?
            .build())
    };
    let expected = owner.to_string();
    let from_server =
        move |m: &zbus::Message| m.header().sender().is_some_and(|s| s.as_str() == expected);
    let from_server_too = from_server.clone();
    let stream = |r| async move {
        MessageStream::for_match_rule(r, conn, None)
            .await
            .context("subscribing to notification signals")
    };
    let actions = stream(rule("ActionInvoked")?).await?.filter_map(move |m| {
        let m = m.ok().filter(|m| from_server(m))?;
        let (id, key): (u32, String) = m.body().deserialize().ok()?;
        Some(Signal::Action(id, key))
    });
    let closed = stream(rule("NotificationClosed")?)
        .await?
        .filter_map(move |m| {
            let m = m.ok().filter(|m| from_server_too(m))?;
            let (id, _reason): (u32, u32) = m.body().deserialize().ok()?;
            Some(Signal::Closed(id))
        });
    Ok(Box::pin(actions.race(closed).race(changes)))
}

async fn wait_for(mut sigs: Signals, id: u32, timeout: Duration) -> Result<Option<String>> {
    let events = async {
        while let Some(s) = sigs.next().await {
            match s {
                Signal::Action(i, key) if i == id => return Some(key),
                Signal::Closed(i) if i == id => return None,
                Signal::ServerChanged => return None,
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

pub fn show(n: &Notification) -> Result<u32> {
    async_io::block_on(async { notify(&session().await?, n).await })
}

pub fn close(id: u32) -> Result<()> {
    async_io::block_on(async { close_on(&session().await?, id).await })
}

pub fn wait_action(id: u32, timeout: Duration) -> Result<Option<String>> {
    async_io::block_on(async {
        let conn = session().await?;
        let sigs = signals(&conn).await?;
        wait_for(sigs, id, timeout).await
    })
}

pub fn show_and_wait(n: &Notification, timeout: Duration) -> Result<(u32, Option<String>)> {
    async_io::block_on(async {
        let conn = session().await?;
        let sigs = signals(&conn).await?;
        let id = notify(&conn, n).await?;
        Ok((id, wait_for(sigs, id, timeout).await?))
    })
}

pub fn send(app: &str, summary: &str, body: &str) -> Result<u32> {
    show(&Notification::new(app, summary).body(body))
}

pub fn problem(app: &str, summary: &str, body: &str) {
    let (a, su, bo) = (app.to_string(), summary.to_string(), body.to_string());
    let spawned = std::thread::Builder::new()
        .name("rot-notify".into())
        .spawn(move || {
            if let Err(e) = send(&a, &su, &bo) {
                eprintln!("{a}: {su}: {bo} ({e:#})");
            }
        });
    if let Err(e) = spawned {
        eprintln!("{app}: {summary}: {body} (no notification worker: {e})");
    }
}
