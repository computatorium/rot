use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_channel::{Receiver, Sender};
use futures_lite::StreamExt;
use rot_desktop::abus::{Ev, owner_events, sleep, uncached};
use rot_desktop::bluez::{BLUEZ, I_ADAPTER, I_DEVICE, watch_state};
use zbus::Connection;
use zbus::zvariant::ObjectPath;

use crate::live::{Op, Update};

pub const AGENT_PATH: &str = "/org/rot/settings/agent";
const I_AGENT_MANAGER: &str = "org.bluez.AgentManager1";
const CAPABILITY: &str = "KeyboardDisplay";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskKind {
    Confirm { passkey: u32 },

    Pin,

    Passkey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Pin(String),
    Passkey(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    Ask {
        id: u64,
        device: String,
        kind: AskKind,
    },

    ShowPin {
        device: String,
        pin: String,
    },

    ShowPasskey {
        device: String,
        passkey: u32,
        entered: u16,
    },

    Cancelled(Vec<u64>),
}

#[derive(Default)]
pub struct AgentState {
    next: u64,
    open: HashMap<u64, (AskKind, Sender<Answer>)>,
}

impl AgentState {
    pub fn ask(&mut self, kind: AskKind) -> (u64, Receiver<Answer>) {
        self.next += 1;
        let (tx, rx) = async_channel::bounded(1);
        self.open.insert(self.next, (kind, tx));
        (self.next, rx)
    }

    pub fn answer(&mut self, id: u64, a: Answer) -> bool {
        let fits = match (self.open.get(&id).map(|o| &o.0), &a) {
            (None, _) => return false,
            (Some(_), Answer::No) => true,
            (Some(AskKind::Confirm { .. }), Answer::Yes) => true,
            (Some(AskKind::Pin), Answer::Pin(p)) => !p.is_empty() && p.len() <= 16,
            (Some(AskKind::Passkey), Answer::Passkey(k)) => *k <= 999_999,
            _ => false,
        };
        if !fits {
            return false;
        }
        if let Some((_, tx)) = self.open.remove(&id) {
            let _ = tx.try_send(a);
        }
        true
    }

    pub fn cancel(&mut self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.open.drain().map(|(id, _)| id).collect();
        ids.sort_unstable();
        ids
    }
}

pub type Notify = Box<dyn Fn(AgentEvent) -> bool + Send + Sync>;

pub struct Shared {
    state: Mutex<AgentState>,
    notify: Notify,
}

impl Shared {
    pub fn new(notify: Notify) -> Arc<Shared> {
        Arc::new(Shared {
            state: Mutex::default(),
            notify,
        })
    }

    pub fn answer(&self, id: u64, a: Answer) -> bool {
        self.state.lock().is_ok_and(|mut s| s.answer(id, a))
    }

    async fn ask(&self, device: &ObjectPath<'_>, kind: AskKind) -> Result<Answer, AgentError> {
        let (id, rx) = self
            .state
            .lock()
            .map_err(|_| AgentError::Rejected("agent unavailable".into()))?
            .ask(kind.clone());
        let device = device.to_string();
        if !(self.notify)(AgentEvent::Ask { id, device, kind }) {
            self.cancel();
            return Err(AgentError::Canceled("nobody to ask".into()));
        }
        match rx.recv().await {
            Ok(Answer::No) => Err(AgentError::Rejected("rejected by the user".into())),
            Ok(a) => Ok(a),
            Err(_) => Err(AgentError::Canceled("cancelled".into())),
        }
    }

    fn cancel(&self) {
        let ids = self
            .state
            .lock()
            .map(|mut s| s.cancel())
            .unwrap_or_default();
        if !ids.is_empty() {
            (self.notify)(AgentEvent::Cancelled(ids));
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
pub enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    Rejected(String),
    Canceled(String),
}

pub struct Agent(pub Arc<Shared>);

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {
        self.0.cancel();
    }

    async fn request_pin_code(&self, device: ObjectPath<'_>) -> Result<String, AgentError> {
        match self.0.ask(&device, AskKind::Pin).await? {
            Answer::Pin(p) => Ok(p),
            _ => Err(AgentError::Rejected("no PIN".into())),
        }
    }

    fn display_pin_code(&self, device: ObjectPath<'_>, pincode: String) {
        (self.0.notify)(AgentEvent::ShowPin {
            device: device.to_string(),
            pin: pincode,
        });
    }

    async fn request_passkey(&self, device: ObjectPath<'_>) -> Result<u32, AgentError> {
        match self.0.ask(&device, AskKind::Passkey).await? {
            Answer::Passkey(k) => Ok(k),
            _ => Err(AgentError::Rejected("no passkey".into())),
        }
    }

    fn display_passkey(&self, device: ObjectPath<'_>, passkey: u32, entered: u16) {
        (self.0.notify)(AgentEvent::ShowPasskey {
            device: device.to_string(),
            passkey,
            entered,
        });
    }

    async fn request_confirmation(
        &self,
        device: ObjectPath<'_>,
        passkey: u32,
    ) -> Result<(), AgentError> {
        self.0.ask(&device, AskKind::Confirm { passkey }).await?;
        Ok(())
    }

    fn request_authorization(&self, _device: ObjectPath<'_>) -> Result<(), AgentError> {
        Err(AgentError::Rejected("not supported".into()))
    }

    fn authorize_service(&self, _device: ObjectPath<'_>, _uuid: String) -> Result<(), AgentError> {
        Err(AgentError::Rejected("not supported".into()))
    }

    fn cancel(&self) {
        self.0.cancel();
    }
}

async fn register(conn: &Connection) -> Result<(), String> {
    let m = uncached(conn, BLUEZ, "/org/bluez", I_AGENT_MANAGER)
        .await
        .map_err(|e| e.to_string())?;
    let path = ObjectPath::try_from(AGENT_PATH).map_err(|e| e.to_string())?;
    m.call::<_, _, ()>("RegisterAgent", &(&path, CAPABILITY))
        .await
        .map_err(|e| e.to_string())?;
    m.call::<_, _, ()>("RequestDefaultAgent", &(&path,))
        .await
        .map_err(|e| e.to_string())
}

async fn registrar(conn: &Connection) -> Result<(), String> {
    let e = |e: zbus::Error| format!("{BLUEZ}: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let (owned, mut events) = owner_events(&dbus, BLUEZ).await.map_err(e)?;
    let mut want = owned;
    loop {
        if want {
            let mut last = String::new();
            for _ in 0..4 {
                match register(conn).await {
                    Ok(()) => {
                        last.clear();
                        break;
                    }
                    Err(e) => last = e,
                }
                sleep(std::time::Duration::from_millis(500)).await;
            }
            if !last.is_empty() {
                eprintln!("rot-settings: bluetooth agent not registered: {last}");
            }
        }
        want = match events.next().await {
            Some(Ev::Owner(o)) => o,
            Some(Ev::Changed) => false,
            None => return Err("D-Bus connection closed".into()),
        };
    }
}

pub async fn service(conn: &Connection, waker: &rot_ui::Waker) -> Result<(), String> {
    let feed = watch_state(conn, "rot-settings", "bluetooth", |s| {
        waker.send_latest(
            "bluetooth",
            Update::Bt(
                s.ok_or_else(|| "The Bluetooth service (bluez) is not running.".to_string()),
            ),
        )
    });
    futures_lite::future::try_zip(feed, registrar(conn))
        .await
        .map(|_| ())
}

fn failed(e: zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, Some(msg), _) if !msg.is_empty() => {
            format!("Bluetooth: {msg} ({name})")
        }
        e => format!("Bluetooth: {e}"),
    }
}

pub async fn act(conn: &Connection, op: &Op) -> Result<(), String> {
    let call = async |path: &str, iface: &str, method: &str| -> Result<(), String> {
        let p = uncached(conn, BLUEZ, path, iface).await.map_err(failed)?;
        p.call::<_, _, ()>(method, &()).await.map_err(failed)
    };
    let set = async |path: &str, iface: &str, prop: &str, on: bool| -> Result<(), String> {
        let p = uncached(conn, BLUEZ, path, iface).await.map_err(failed)?;
        p.set_property(prop, on)
            .await
            .map_err(|e| format!("Bluetooth: {e}"))
    };
    match op {
        Op::BtPower { adapter, on } => rot_desktop::bluez::set_power(conn, adapter, *on).await,
        Op::BtDiscoverable { adapter, on } => set(adapter, I_ADAPTER, "Discoverable", *on).await,
        Op::BtScan { adapter, on } => {
            let m = if *on {
                "StartDiscovery"
            } else {
                "StopDiscovery"
            };
            call(adapter, I_ADAPTER, m).await
        }
        Op::BtPair { device } => call(device, I_DEVICE, "Pair").await,
        Op::BtConnect { device } => call(device, I_DEVICE, "Connect").await,
        Op::BtDisconnect { device } => call(device, I_DEVICE, "Disconnect").await,
        Op::BtTrust { device, on } => set(device, I_DEVICE, "Trusted", *on).await,
        Op::BtRemove { adapter, device } => {
            let p = uncached(conn, BLUEZ, adapter, I_ADAPTER)
                .await
                .map_err(failed)?;
            let d = ObjectPath::try_from(device.as_str()).map_err(|e| e.to_string())?;
            p.call::<_, _, ()>("RemoveDevice", &(d,))
                .await
                .map_err(failed)
        }
        _ => Ok(()),
    }
}
