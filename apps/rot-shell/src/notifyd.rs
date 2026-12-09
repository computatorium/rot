//! `org.freedesktop.Notifications` on the session bus. D-Bus calls are
//! answered on zbus's executor thread; everything else goes to the loop
//! through the channel. Signals are emitted from the loop's thread.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use smithay_client_toolkit::reexports::calloop::channel::Sender;
use zbus::blocking::Connection;
use zbus::zvariant::OwnedValue;

use crate::Msg;
use crate::notify::Incoming;

pub const NAME: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";

struct Server {
    tx: Sender<Msg>,
    next_id: Arc<AtomicU32>,
}

impl Server {
    fn allocate(&self, replaces: u32) -> u32 {
        if replaces != 0 {
            return replaces;
        }
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                return id;
            }
        }
    }
}

fn hint_u8(h: &HashMap<String, OwnedValue>, k: &str) -> Option<u8> {
    let v = h.get(k)?;
    v.downcast_ref::<u8>().ok()
}

fn hint_bool(h: &HashMap<String, OwnedValue>, k: &str) -> bool {
    h.get(k)
        .and_then(|v| v.downcast_ref::<bool>().ok())
        .unwrap_or(false)
}

fn hint_str(h: &HashMap<String, OwnedValue>, k: &str) -> String {
    h.get(k)
        .and_then(|v| v.downcast_ref::<&str>().ok())
        .unwrap_or_default()
        .to_string()
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<&'static str> {
        // No "persistence": notifications live only in memory.
        vec!["body", "actions", "body-markup"]
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = self.allocate(replaces_id);
        let inc = Incoming {
            id,
            app: app_name,
            summary,
            body,
            actions,
            urgency: hint_u8(&hints, "urgency"),
            transient: hint_bool(&hints, "transient"),
            category: hint_str(&hints, "category"),
            expire_timeout,
        };
        let _ = self.tx.send(Msg::Notify(Box::new(inc)));
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.tx.send(Msg::CloseNotification(id));
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "rot-shell".into(),
            "Rot".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
}

/// Claim the name. `Ok(None)` when another daemon owns it.
pub fn start(tx: Sender<Msg>) -> zbus::Result<Option<Connection>> {
    let conn = Connection::session()?;
    conn.object_server().at(
        PATH,
        Server {
            tx,
            next_id: Arc::new(AtomicU32::new(1)),
        },
    )?;
    let flags = zbus::fdo::RequestNameFlags::DoNotQueue;
    match conn.request_name_with_flags(NAME, flags.into()) {
        Ok(
            zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner,
        ) => Ok(Some(conn)),
        Ok(_) | Err(zbus::Error::NameTaken) => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn closed(conn: &Connection, id: u32, reason: u32) {
    if let Err(e) = conn.emit_signal(
        None::<&str>,
        PATH,
        NAME,
        "NotificationClosed",
        &(id, reason),
    ) {
        eprintln!("rot-shell: NotificationClosed({id}): {e}");
    }
}

pub fn action(conn: &Connection, id: u32, key: &str) {
    if let Err(e) = conn.emit_signal(None::<&str>, PATH, NAME, "ActionInvoked", &(id, key)) {
        eprintln!("rot-shell: ActionInvoked({id}, {key}): {e}");
    }
}
