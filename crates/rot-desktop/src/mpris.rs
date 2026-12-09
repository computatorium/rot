use std::collections::HashMap;

use futures_lite::{StreamExt, future};
use zbus::Connection;
use zbus::zvariant::OwnedValue;

use crate::abus::{detach, rule_events, uncached};

pub const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const I_PLAYER: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    PlayPause,
    Next,
    Previous,
}

impl Control {
    fn method(self) -> &'static str {
        match self {
            Control::PlayPause => "PlayPause",
            Control::Next => "Next",
            Control::Previous => "Previous",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub bus: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

async fn read_player(conn: &Connection, bus: &str) -> zbus::Result<Track> {
    let p = uncached(conn, bus, PATH, I_PLAYER).await?;
    let status: String = p.get_property("PlaybackStatus").await?;
    let mut meta: HashMap<String, OwnedValue> = p.get_property("Metadata").await?;
    let title = meta
        .remove("xesam:title")
        .and_then(|v| String::try_from(v).ok())
        .unwrap_or_default();
    let artist = meta
        .remove("xesam:artist")
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .map(|a| a.join(", "))
        .unwrap_or_default();
    Ok(Track {
        bus: bus.to_owned(),
        title,
        artist,
        playing: status == "Playing",
    })
}

async fn current(conn: &Connection, dbus: &zbus::fdo::DBusProxy<'_>) -> zbus::Result<Option<Track>> {
    let mut found = Vec::new();
    for name in dbus.list_names().await? {
        if name.starts_with(PREFIX)
            && let Ok(t) = read_player(conn, name.as_str()).await
        {
            found.push(t);
        }
    }
    found.sort_by_key(|t| !t.playing);
    Ok(found.into_iter().next())
}

pub async fn watch(
    conn: &Connection,
    send: impl Fn(Option<Track>) -> bool,
) -> Result<(), String> {
    let e = |e: zbus::Error| format!("mpris: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let owners = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .and_then(|b| b.interface("org.freedesktop.DBus"))
        .and_then(|b| b.member("NameOwnerChanged"))
        .map_err(e)?
        .build();
    let props = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.path(PATH))
        .map_err(e)?
        .build();
    let mut events = Box::pin(
        rule_events(conn, owners)
            .await
            .map_err(e)?
            .race(rule_events(conn, props).await.map_err(e)?),
    );
    let mut last: Option<Option<Track>> = None;
    loop {
        let cur = current(conn, &dbus).await.map_err(e)?;
        if last.as_ref() != Some(&cur) {
            if !send(cur.clone()) {
                return Ok(());
            }
            last = Some(cur);
        }
        if events.next().await.is_none() {
            return Err("D-Bus connection closed".into());
        }
        while let Some(Some(_)) = future::poll_once(events.next()).await {}
    }
}

pub fn control(conn: &Connection, program: &'static str, bus: &str, what: Control) {
    let (c, bus) = (conn.clone(), bus.to_owned());
    detach(conn, program, what.method(), async move {
        let p = uncached(&c, &bus, PATH, I_PLAYER)
            .await
            .map_err(|e| e.to_string())?;
        p.call_method(what.method(), &())
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
}
