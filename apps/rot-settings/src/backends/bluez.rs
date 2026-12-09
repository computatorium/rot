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

    #[cfg(test)]
    pub fn is_open(&self, id: u64) -> bool {
        self.open.contains_key(&id)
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

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex as StdMutex;

    use futures_lite::future;
    use zbus::connection::Builder;
    use zbus::zvariant::Value;

    use super::*;

    fn v<'a>(x: impl Into<Value<'a>>) -> OwnedValue {
        OwnedValue::try_from(x.into()).unwrap()
    }

    fn op(p: &str) -> OwnedObjectPath {
        OwnedObjectPath::try_from(p).unwrap()
    }

    fn props(l: Vec<(&str, OwnedValue)>) -> Props {
        l.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    fn device(
        addr: &str,
        alias: Option<&str>,
        icon: Option<&str>,
        flags: (bool, bool, bool),
    ) -> HashMap<String, Props> {
        let mut p = vec![
            ("Address", v(addr)),
            (
                "Adapter",
                v(ObjectPath::try_from("/org/bluez/hci0").unwrap()),
            ),
            ("Paired", v(flags.0)),
            ("Connected", v(flags.1)),
            ("Trusted", v(flags.2)),
        ];
        if let Some(a) = alias {
            p.push(("Alias", v(a)));
        }
        if let Some(i) = icon {
            p.push(("Icon", v(i)));
        }
        HashMap::from([(I_DEVICE.to_string(), props(p))])
    }

    /// Two adapters (only the first counts), four devices (one of them on
    /// the second adapter, one with a battery) and unrelated objects.
    pub fn fixture() -> Tree {
        let mut t = Tree::new();
        t.insert(
            op("/org/bluez/hci0"),
            HashMap::from([(
                I_ADAPTER.to_string(),
                props(vec![
                    ("Address", v("00:11:22:33:44:55")),
                    ("Alias", v("laptop")),
                    ("Powered", v(true)),
                    ("Discoverable", v(false)),
                    ("Discovering", v(true)),
                ]),
            )]),
        );
        t.insert(
            op("/org/bluez/hci1"),
            HashMap::from([(
                I_ADAPTER.to_string(),
                props(vec![("Address", v("AA:BB:CC:DD:EE:FF"))]),
            )]),
        );
        t.insert(
            op("/org/bluez/hci0/dev_1"),
            device(
                "11:11:11:11:11:11",
                Some("Zed Buds"),
                Some("audio-headset"),
                (true, true, true),
            ),
        );
        let mut buds = t[&op("/org/bluez/hci0/dev_1")].clone();
        buds.insert(I_BATTERY.to_string(), props(vec![("Percentage", v(80u8))]));
        t.insert(op("/org/bluez/hci0/dev_1"), buds);
        t.insert(
            op("/org/bluez/hci0/dev_2"),
            device(
                "22:22:22:22:22:22",
                Some("Keyboard K1"),
                Some("input-keyboard"),
                (true, false, false),
            ),
        );
        t.insert(
            op("/org/bluez/hci0/dev_3"),
            device("33:33:33:33:33:33", None, None, (false, false, false)),
        );
        t.insert(
            op("/org/bluez/hci0/dev_4"),
            device(
                "44:44:44:44:44:44",
                Some("alpha"),
                Some("phone"),
                (false, false, false),
            ),
        );
        let mut other = device(
            "55:55:55:55:55:55",
            Some("Elsewhere"),
            None,
            (false, false, false),
        );
        other.get_mut(I_DEVICE).unwrap().insert(
            "Adapter".into(),
            v(ObjectPath::try_from("/org/bluez/hci1").unwrap()),
        );
        t.insert(op("/org/bluez/hci1/dev_5"), other);
        t.insert(
            op("/org/bluez"),
            HashMap::from([(I_AGENT_MANAGER.to_string(), Props::new())]),
        );
        t
    }

    #[test]
    fn the_object_tree_becomes_the_page_state() {
        let st = build(&fixture());
        let a = st.adapter.as_ref().unwrap();
        assert_eq!(
            (
                a.path.as_str(),
                a.name.as_str(),
                a.powered,
                a.discoverable,
                a.discovering
            ),
            ("/org/bluez/hci0", "laptop", true, false, true)
        );
        let names: Vec<&str> = st.devices.iter().map(|d| d.name.as_str()).collect();
        // Connected, then paired, then the rest by name; an unnamed device
        // shows its address; the other adapter's device is not listed.
        assert_eq!(
            names,
            ["Zed Buds", "Keyboard K1", "33:33:33:33:33:33", "alpha"]
        );
        let buds = &st.devices[0];
        assert_eq!(
            (buds.paired, buds.connected, buds.trusted, buds.battery),
            (true, true, true, Some(80))
        );
        assert_eq!(buds.category(), "Headset");
        assert_eq!(st.devices[1].category(), "Keyboard");
        assert_eq!(st.devices[2].category(), "Device");
        assert_eq!(st.devices[3].battery, None);
    }

    #[test]
    fn no_adapter_means_no_devices() {
        let mut t = fixture();
        t.retain(|k, _| !k.as_str().ends_with("hci0") && !k.as_str().ends_with("hci1"));
        let st = build(&t);
        assert!(st.adapter.is_none());
        assert!(st.devices.is_empty());
        assert_eq!(build(&Tree::new()), BtState::default());
    }

    #[test]
    fn requests_are_answered_once_and_only_with_a_fitting_answer() {
        let mut s = AgentState::default();
        let (c, crx) = s.ask(AskKind::Confirm { passkey: 123456 });
        let (p, prx) = s.ask(AskKind::Pin);
        let (k, krx) = s.ask(AskKind::Passkey);
        assert!(!s.answer(c, Answer::Pin("0000".into())), "does not fit");
        assert!(s.is_open(c));
        assert!(s.answer(c, Answer::Yes));
        assert!(!s.answer(c, Answer::Yes), "answered once");
        assert_eq!(crx.try_recv(), Ok(Answer::Yes));
        assert!(!s.answer(p, Answer::Pin(String::new())), "an empty PIN");
        assert!(s.answer(p, Answer::Pin("0000".into())));
        assert_eq!(prx.try_recv(), Ok(Answer::Pin("0000".into())));
        assert!(!s.answer(k, Answer::Passkey(1_000_000)));
        assert!(s.answer(k, Answer::No), "any request can be refused");
        assert_eq!(krx.try_recv(), Ok(Answer::No));
        assert!(!s.answer(99, Answer::No), "unknown request");
    }

    #[test]
    fn cancel_closes_every_open_request() {
        let mut s = AgentState::default();
        let (a, arx) = s.ask(AskKind::Pin);
        let (b, brx) = s.ask(AskKind::Passkey);
        assert_eq!(s.cancel(), [a, b]);
        assert!(arx.try_recv().is_err() && arx.is_closed());
        assert!(brx.is_closed());
        assert!(!s.answer(a, Answer::No), "too late");
        assert!(s.cancel().is_empty());
    }

    /// A private bus (never the real system bus); `None` without
    /// `dbus-daemon`.
    fn private_bus() -> Option<(Child, String)> {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut addr = String::new();
        BufReader::new(child.stdout.take()?)
            .read_line(&mut addr)
            .ok()?;
        Some((child, addr.trim().to_string()))
    }

    struct FakeManager(Tree);

    #[zbus::interface(name = "org.freedesktop.DBus.ObjectManager")]
    impl FakeManager {
        fn get_managed_objects(&self) -> Tree {
            self.0
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        v.iter()
                            .map(|(i, p)| {
                                (
                                    i.clone(),
                                    p.iter()
                                        .map(|(n, x)| (n.clone(), x.try_clone().unwrap()))
                                        .collect(),
                                )
                            })
                            .collect(),
                    )
                })
                .collect()
        }
    }

    async fn conn(
        addr: &str,
        setup: impl FnOnce(Builder<'static>) -> Builder<'static>,
    ) -> Connection {
        setup(Builder::address(addr).unwrap().internal_executor(false))
            .build()
            .await
            .unwrap()
    }

    /// A fake `org.bluez` serves the fixture; `read` maps it; a client
    /// calls the agent like BlueZ does and the answers come back.
    #[test]
    fn over_a_private_bus_the_tree_is_read_and_the_agent_asks() {
        let Some((mut daemon, addr)) = private_bus() else {
            return;
        };
        let events: Arc<StdMutex<Vec<AgentEvent>>> = Arc::default();
        let log = events.clone();
        let shared = Shared::new(Box::new(move |e| {
            log.lock().unwrap().push(e);
            true
        }));
        let out = async_io::block_on(async {
            let bluez = conn(&addr, |b| {
                b.serve_at("/", FakeManager(fixture()))
                    .unwrap()
                    .name(BLUEZ)
                    .unwrap()
            })
            .await;
            let me = shared.clone();
            let ours = conn(&addr, |b| b.serve_at(AGENT_PATH, Agent(me)).unwrap()).await;
            let scenario = async {
                let st = read(&ours).await.unwrap();
                assert_eq!(st, build(&fixture()));

                let dest = ours.unique_name().unwrap().to_string();
                let dev = ObjectPath::try_from("/org/bluez/hci0/dev_2").unwrap();
                let p = uncached(&bluez, &dest, AGENT_PATH, "org.bluez.Agent1")
                    .await
                    .unwrap();
                // Confirm: the UI is asked, answers yes.
                let args = (&dev, 123456u32);
                let call = p.call::<_, _, ()>("RequestConfirmation", &args);
                let answer = async {
                    loop {
                        let first = events.lock().unwrap().first().cloned();
                        if let Some(AgentEvent::Ask { id, kind, .. }) = first {
                            assert_eq!(kind, AskKind::Confirm { passkey: 123456 });
                            assert!(shared.answer(id, Answer::Yes));
                            return;
                        }
                        sleep(std::time::Duration::from_millis(10)).await;
                    }
                };
                let (r, ()) = future::zip(call, answer).await;
                r.unwrap();
                // PIN request refused by the user: Rejected.
                events.lock().unwrap().clear();
                let args = (&dev,);
                let call = p.call::<_, _, String>("RequestPinCode", &args);
                let refuse = async {
                    loop {
                        let first = events.lock().unwrap().first().cloned();
                        if let Some(AgentEvent::Ask { id, .. }) = first {
                            assert!(shared.answer(id, Answer::No));
                            return;
                        }
                        sleep(std::time::Duration::from_millis(10)).await;
                    }
                };
                let (r, ()) = future::zip(call, refuse).await;
                assert!(format!("{}", r.unwrap_err()).contains("Rejected"));
                // Everything else is refused outright.
                let r = p
                    .call::<_, _, ()>("AuthorizeService", &(&dev, "0000110b"))
                    .await;
                assert!(format!("{}", r.unwrap_err()).contains("Rejected"));
                let r = p.call::<_, _, ()>("RequestAuthorization", &(&dev,)).await;
                assert!(r.is_err());
                // A display request reaches the UI without blocking.
                events.lock().unwrap().clear();
                p.call::<_, _, ()>("DisplayPasskey", &(&dev, 42u32, 2u16))
                    .await
                    .unwrap();
                assert_eq!(
                    events.lock().unwrap().as_slice(),
                    [AgentEvent::ShowPasskey {
                        device: dev.to_string(),
                        passkey: 42,
                        entered: 2
                    }]
                );
                Ok::<(), String>(())
            };
            future::or(
                scenario,
                future::or(
                    rot_desktop::abus::drive(&bluez),
                    rot_desktop::abus::drive(&ours),
                ),
            )
            .await
        });
        out.unwrap();
        let _ = daemon.kill();
        let _ = daemon.wait();
    }
}
