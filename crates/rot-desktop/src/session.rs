use std::collections::HashMap;
use std::pin::Pin;

use futures_lite::{Stream, StreamExt};
use zbus::Connection;
use zbus::zvariant::Value;

use crate::abus::uncached;

pub const LOGIND: &str = "org.freedesktop.login1";
pub const MANAGER_PATH: &str = "/org/freedesktop/login1";
pub const SESSION_PATH: &str = "/org/freedesktop/login1/session/auto";
pub const I_MANAGER: &str = "org.freedesktop.login1.Manager";
pub const I_SESSION: &str = "org.freedesktop.login1.Session";
const I_PROPERTIES: &str = "org.freedesktop.DBus.Properties";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEvent {
    Sleep(bool),
    Lock,
    Unlock,
    LockedHint(bool),
}

pub type EventStream = Pin<Box<dyn Stream<Item = SessionEvent> + Send>>;

pub async fn locked_hint(conn: &Connection) -> zbus::Result<bool> {
    uncached(conn, LOGIND, SESSION_PATH, I_SESSION)
        .await?
        .get_property("LockedHint")
        .await
}

pub async fn id(conn: &Connection) -> zbus::Result<String> {
    uncached(conn, LOGIND, SESSION_PATH, I_SESSION)
        .await?
        .get_property("Id")
        .await
}

pub async fn set_locked_hint(conn: &Connection, locked: bool) -> zbus::Result<()> {
    uncached(conn, LOGIND, SESSION_PATH, I_SESSION)
        .await?
        .call_method("SetLockedHint", &(locked,))
        .await
        .map(|_| ())
}

type Changed<'a> = (String, HashMap<String, Value<'a>>, Vec<String>);

pub async fn events(conn: &Connection) -> zbus::Result<EventStream> {
    let mgr = uncached(conn, LOGIND, MANAGER_PATH, I_MANAGER).await?;
    let session = uncached(conn, LOGIND, SESSION_PATH, I_SESSION).await?;
    let props = uncached(conn, LOGIND, SESSION_PATH, I_PROPERTIES).await?;

    let sleep = mgr
        .receive_signal("PrepareForSleep")
        .await?
        .filter_map(|m| m.body().deserialize::<bool>().ok().map(SessionEvent::Sleep));
    let lock = session
        .receive_signal("Lock")
        .await?
        .map(|_| SessionEvent::Lock);
    let unlock = session
        .receive_signal("Unlock")
        .await?
        .map(|_| SessionEvent::Unlock);
    let hint = props
        .receive_signal("PropertiesChanged")
        .await?
        .filter_map(|m| {
            let body = m.body();
            let (iface, changed, _): Changed<'_> = body.deserialize().ok()?;
            if iface != I_SESSION {
                return None;
            }
            match changed.get("LockedHint")? {
                Value::Bool(b) => Some(SessionEvent::LockedHint(*b)),
                _ => None,
            }
        });
    Ok(Box::pin(sleep.race(lock).race(unlock).race(hint)))
}
