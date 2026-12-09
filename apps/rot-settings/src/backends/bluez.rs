//! Bluetooth: BlueZ over the system bus, on the one D-Bus worker
//! ([`super::bus`]).
//!
//! The state is the whole `org.freedesktop.DBus.ObjectManager` tree of
//! `org.bluez`, read again (one call, bursts coalesced) when objects come
//! and go or any property below `/org/bluez` changes, and mapped to
//! [`BtState`] by [`build`]. Pairing needs an agent: Settings serves a
//! minimal `org.bluez.Agent1` on the system bus (capability
//! `KeyboardDisplay`) while the Bluetooth page is in use. Confirmations and
//! PIN or passkey entry go to the UI as [`AgentEvent`]s and come back as
//! [`Answer`]s; everything else (service authorization, unsolicited
//! authorization) is refused. The request bookkeeping is [`AgentState`], a
//! plain state machine.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_channel::{Receiver, Sender};
use futures_lite::StreamExt;
use rot_desktop::abus::{Ev, owner_events, sleep, uncached, watch};
use rot_desktop::backend::Reporter;
use zbus::Connection;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};

use crate::live::{Op, Update};

pub const BLUEZ: &str = "org.bluez";
pub const AGENT_PATH: &str = "/org/rot/settings/agent";
const I_ADAPTER: &str = "org.bluez.Adapter1";
const I_DEVICE: &str = "org.bluez.Device1";
const I_BATTERY: &str = "org.bluez.Battery1";
const I_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const I_AGENT_MANAGER: &str = "org.bluez.AgentManager1";
const CAPABILITY: &str = "KeyboardDisplay";

// -- model ----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub path: String,
    pub name: String,
    pub powered: bool,
    pub discoverable: bool,
    pub discovering: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtDevice {
    pub path: String,
    pub address: String,
    /// The alias (what the user sees), else the name, else the address.
    pub name: String,
    /// BlueZ's icon name ("audio-headset", "input-keyboard", …).
    pub icon: Option<String>,
    pub paired: bool,
    pub connected: bool,
    pub trusted: bool,
    /// `org.bluez.Battery1`, when the device reports one.
    pub battery: Option<u8>,
}

impl BtDevice {
    /// The category as text.
    pub fn category(&self) -> &'static str {
        match self.icon.as_deref().unwrap_or("") {
            "audio-headset" => "Headset",
            "audio-headphones" => "Headphones",
            "audio-card" | "audio-speakers" => "Speaker",
            "input-keyboard" => "Keyboard",
            "input-mouse" => "Mouse",
            "input-tablet" => "Tablet",
            "input-gaming" => "Game controller",
            "phone" => "Phone",
            "computer" => "Computer",
            "printer" => "Printer",
            "camera-photo" | "camera-video" => "Camera",
            "modem" => "Modem",
            "network-wireless" => "Network",
            _ => "Device",
        }
    }
}

/// The first adapter and the devices that belong to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BtState {
    pub adapter: Option<Adapter>,
    pub devices: Vec<BtDevice>,
}

type Props = HashMap<String, OwnedValue>;
/// What `GetManagedObjects` returns.
pub type Tree = HashMap<OwnedObjectPath, HashMap<String, Props>>;

fn get<T: TryFrom<OwnedValue>>(p: &Props, k: &str) -> Option<T> {
    T::try_from(p.get(k)?.try_clone().ok()?).ok()
}

fn flag(p: &Props, k: &str) -> bool {
    get(p, k).unwrap_or(false)
}

/// The object tree as the page's state. Devices: connected first, then
/// paired, then the rest, each by name.
pub fn build(tree: &Tree) -> BtState {
    let mut paths: Vec<&OwnedObjectPath> = tree.keys().collect();
    paths.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let adapter = paths.iter().find_map(|p| {
        let a = tree[*p].get(I_ADAPTER)?;
        let address: String = get(a, "Address").unwrap_or_default();
        Some(Adapter {
            path: p.to_string(),
            name: get(a, "Alias")
                .or_else(|| get(a, "Name"))
                .unwrap_or(address),
            powered: flag(a, "Powered"),
            discoverable: flag(a, "Discoverable"),
            discovering: flag(a, "Discovering"),
        })
    });
    let mut devices: Vec<BtDevice> = paths
        .iter()
        .filter_map(|p| {
            let ifaces = &tree[*p];
            let d = ifaces.get(I_DEVICE)?;
            let owner: OwnedObjectPath = get(d, "Adapter")?;
            if adapter.as_ref().is_none_or(|a| a.path != owner.as_str()) {
                return None;
            }
            let address: String = get(d, "Address")?;
            let name = get::<String>(d, "Alias")
                .filter(|s| !s.is_empty())
                .or_else(|| get::<String>(d, "Name").filter(|s| !s.is_empty()))
                .unwrap_or_else(|| address.clone());
            Some(BtDevice {
                path: p.to_string(),
                address,
                name,
                icon: get(d, "Icon"),
                paired: flag(d, "Paired"),
                connected: flag(d, "Connected"),
                trusted: flag(d, "Trusted"),
                battery: ifaces
                    .get(I_BATTERY)
                    .and_then(|b| get::<u8>(b, "Percentage")),
            })
        })
        .collect();
    devices.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then(b.paired.cmp(&a.paired))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.address.cmp(&b.address))
    });
    BtState { adapter, devices }
}

pub async fn read(conn: &Connection) -> Result<BtState, String> {
    let p = uncached(conn, BLUEZ, "/", I_MANAGER)
        .await
        .map_err(|e| e.to_string())?;
    let tree: Tree = p
        .call("GetManagedObjects", &())
        .await
        .map_err(|e| e.to_string())?;
    Ok(build(&tree))
}

// -- the agent ------------------------------------------------------------

/// What a pairing request wants from the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskKind {
    /// Does this passkey match the one on the device?
    Confirm { passkey: u32 },
    /// The device's PIN code (text).
    Pin,
    /// A passkey of up to six digits.
    Passkey,
}

/// The user's answer to an [`AskKind`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Pin(String),
    Passkey(u32),
}

/// From the agent to the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    /// Ask the user; answer with the same `id`.
    Ask {
        id: u64,
        device: String,
        kind: AskKind,
    },
    /// Show a PIN code to type on the device.
    ShowPin { device: String, pin: String },
    /// Show a passkey to type on the device (`entered` digits so far).
    ShowPasskey {
        device: String,
        passkey: u32,
        entered: u16,
    },
    /// BlueZ cancelled these requests: take their dialogs down.
    Cancelled(Vec<u64>),
}

/// The open requests of the agent.
#[derive(Default)]
pub struct AgentState {
    next: u64,
    open: HashMap<u64, (AskKind, Sender<Answer>)>,
}

impl AgentState {
    /// A new request; the answer arrives on the receiver, which closes
    /// without one when the request is cancelled.
    pub fn ask(&mut self, kind: AskKind) -> (u64, Receiver<Answer>) {
        self.next += 1;
        let (tx, rx) = async_channel::bounded(1);
        self.open.insert(self.next, (kind, tx));
        (self.next, rx)
    }

    /// Deliver the user's answer. False when the request is gone (BlueZ
    /// cancelled it) or the answer does not fit it (it stays open).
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

    /// BlueZ cancels everything in flight; returns the ids that were open.
    pub fn cancel(&mut self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.open.drain().map(|(id, _)| id).collect();
        ids.sort_unstable();
        ids
    }

}

/// How the agent tells the UI; false once nobody listens.
pub type Notify = Box<dyn Fn(AgentEvent) -> bool + Send + Sync>;

/// The agent's state and its way to the UI, shared by the D-Bus object and
/// the worker that relays the UI's answers.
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

    /// Open a request, tell the UI and wait for the answer.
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

/// The `org.bluez.Agent1` object.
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

    /// Unsolicited authorization of a pairing: refused.
    fn request_authorization(&self, _device: ObjectPath<'_>) -> Result<(), AgentError> {
        Err(AgentError::Rejected("not supported".into()))
    }

    /// Service authorization: refused.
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

/// Register the agent whenever BlueZ appears on the bus.
async fn registrar(conn: &Connection) -> Result<(), String> {
    let e = |e: zbus::Error| format!("{BLUEZ}: {e}");
    let dbus = zbus::fdo::DBusProxy::new(conn).await.map_err(e)?;
    let (owned, mut events) = owner_events(&dbus, BLUEZ).await.map_err(e)?;
    let mut want = owned;
    loop {
        if want {
            // The name can show up a moment before the manager object.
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

// -- the page's feed ------------------------------------------------------

/// The Bluetooth page's feed and agent on the shared system-bus connection.
pub async fn service(conn: &Connection, waker: &rot_ui::Waker) -> Result<(), String> {
    let rules = vec![
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BLUEZ)
            .and_then(|b| b.interface(I_MANAGER))
            .map_err(|e| e.to_string())?
            .build(),
        zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(BLUEZ)
            .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
            .and_then(|b| b.member("PropertiesChanged"))
            .and_then(|b| b.path_namespace("/org/bluez"))
            .map_err(|e| e.to_string())?
            .build(),
    ];
    let mut rep = Reporter::new("rot-settings", "bluetooth");
    let feed = watch(
        conn,
        &mut rep,
        BLUEZ,
        rules,
        async |c: &Connection| read(c).await,
        |s| {
            waker.send_latest(
                "bluetooth",
                Update::Bt(
                    s.ok_or_else(|| "The Bluetooth service (bluez) is not running.".to_string()),
                ),
            )
        },
    );
    futures_lite::future::try_zip(feed, registrar(conn))
        .await
        .map(|_| ())
}

// -- actions --------------------------------------------------------------

fn failed(e: zbus::Error) -> String {
    // BlueZ's errors carry a readable message ("Authentication Failed").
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
        Op::BtPower { adapter, on } => set(adapter, I_ADAPTER, "Powered", *on).await,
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

