use std::collections::HashMap;

use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

use crate::abus::{uncached, watch};
use crate::backend::Reporter;

pub const BLUEZ: &str = "org.bluez";
pub const I_ADAPTER: &str = "org.bluez.Adapter1";
pub const I_DEVICE: &str = "org.bluez.Device1";
const I_BATTERY: &str = "org.bluez.Battery1";
pub const I_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";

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

    pub name: String,

    pub icon: Option<String>,
    pub paired: bool,
    pub connected: bool,
    pub trusted: bool,

    pub battery: Option<u8>,
}

impl BtDevice {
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BtState {
    pub adapter: Option<Adapter>,
    pub devices: Vec<BtDevice>,
}

type Props = HashMap<String, OwnedValue>;

pub type Tree = HashMap<OwnedObjectPath, HashMap<String, Props>>;

fn get<T: TryFrom<OwnedValue>>(p: &Props, k: &str) -> Option<T> {
    T::try_from(p.get(k)?.try_clone().ok()?).ok()
}

fn flag(p: &Props, k: &str) -> bool {
    get(p, k).unwrap_or(false)
}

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

pub fn rules() -> Result<Vec<zbus::MatchRule<'static>>, String> {
    let signal = || zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal);
    Ok(vec![
        signal()
            .sender(BLUEZ)
            .and_then(|b| b.interface(I_MANAGER))
            .map_err(|e| e.to_string())?
            .build(),
        signal()
            .sender(BLUEZ)
            .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
            .and_then(|b| b.member("PropertiesChanged"))
            .and_then(|b| b.path_namespace("/org/bluez"))
            .map_err(|e| e.to_string())?
            .build(),
    ])
}

pub async fn watch_state(
    conn: &Connection,
    program: &'static str,
    label: &'static str,
    send: impl Fn(Option<BtState>) -> bool,
) -> Result<(), String> {
    let mut rep = Reporter::new(program, label);
    watch(
        conn,
        &mut rep,
        BLUEZ,
        rules()?,
        async |c: &Connection| read(c).await,
        send,
    )
    .await
}

pub async fn set_power(conn: &Connection, adapter: &str, on: bool) -> Result<(), String> {
    let p = uncached(conn, BLUEZ, adapter, I_ADAPTER)
        .await
        .map_err(|e| e.to_string())?;
    p.set_property("Powered", on)
        .await
        .map_err(|e| e.to_string())
}
