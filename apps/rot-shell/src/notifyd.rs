//! `org.freedesktop.Notifications` on the shared session-bus connection.
//! D-Bus calls are answered on the bus worker thread; everything else
//! goes to the loop through the waker. Signals are emitted by tasks on
//! the same worker.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

use futures_lite::StreamExt;
use rot_desktop::abus::{Ev, owner_events};
use rot_ui::Waker;
use zbus::Connection;
use zbus::zvariant::OwnedValue;

use crate::Msg;
use crate::notify::Incoming;

pub const NAME: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";

struct Server {
    tx: Waker,
}

/// Ids stay unique across reconnects.
static NEXT_ID: AtomicU32 = AtomicU32::new(1);

impl Server {
    fn allocate(&self, replaces: u32) -> u32 {
        if replaces != 0 {
            return replaces;
        }
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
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
        let mut inc = Incoming {
            id,
            app: app_name,
            summary,
            body,
            actions,
            urgency: hint_u8(&hints, "urgency"),
            transient: hint_bool(&hints, "transient"),
            category: hint_str(&hints, "category"),
            expire_timeout,
            at: jiff::Timestamp::now(),
        };
        inc.clamp();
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

/// Serve the interface on a new session-bus connection (the name is
/// claimed by [`serve`] once the connection runs).
pub fn setup(
    b: zbus::connection::Builder<'static>,
    tx: Waker,
) -> zbus::Result<zbus::connection::Builder<'static>> {
    b.serve_at(PATH, Server { tx })
}

/// Own the name for as long as the connection lives; if another daemon
/// has it, say so once and take over when it leaves. `Err` when the
/// connection is gone.
pub async fn serve(conn: &Connection) -> Result<(), String> {
    let e = |e: zbus::Error| format!("{NAME}: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let (_, mut events) = owner_events(&dbus, NAME).await.map_err(e)?;
    let mut disabled = false;
    loop {
        let flags = zbus::fdo::RequestNameFlags::DoNotQueue;
        match conn.request_name_with_flags(NAME, flags.into()).await {
            Ok(
                zbus::fdo::RequestNameReply::PrimaryOwner
                | zbus::fdo::RequestNameReply::AlreadyOwner,
            ) => {
                if disabled {
                    eprintln!("rot-shell: notifications back: {NAME} is free");
                }
                disabled = false;
            }
            Ok(_) | Err(zbus::Error::NameTaken) => {
                if !disabled {
                    eprintln!(
                        "rot-shell: notifications disabled: another daemon owns {NAME}; waiting for it"
                    );
                }
                disabled = true;
            }
            Err(err) => return Err(e(err)),
        }
        // Wait for the name to change hands (a stream that ends is a lost
        // connection).
        loop {
            match events.next().await {
                Some(Ev::Owner(false)) if disabled => break,
                Some(_) => {}
                None => return Err("D-Bus connection closed".into()),
            }
        }
    }
}

/// Emit a signal without blocking the caller (runs on the bus thread).
fn emit<B>(conn: &Connection, name: &'static str, body: B)
where
    B: serde::Serialize + zbus::zvariant::DynamicType + Send + Sync + 'static,
{
    let c = conn.clone();
    conn.executor()
        .spawn(
            async move {
                if let Err(e) = c.emit_signal(None::<&str>, PATH, NAME, name, &body).await {
                    eprintln!("rot-shell: {name}: {e}");
                }
            },
            name,
        )
        .detach();
}

pub fn closed(conn: &Connection, id: u32, reason: u32) {
    emit(conn, "NotificationClosed", (id, reason));
}

pub fn action(conn: &Connection, id: u32, key: &str) {
    emit(conn, "ActionInvoked", (id, key.to_string()));
}
