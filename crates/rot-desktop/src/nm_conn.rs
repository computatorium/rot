use std::collections::HashMap;
use std::net::IpAddr;

use rot_sys::secret::Secret;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::nm::{
    DevKind, DevState, I_CONNECTION, I_NM, I_SETTINGS, NM_PATH, NetState, SETTINGS_PATH,
    current_user, proxy,
};
use crate::nm_types::{Cidr, Dict, Section, Settings, UnknownName, list, named_enum, number, text};

const SECRET_SETTINGS: &[&str] = &["802-11-wireless-security", "802-1x", "vpn", "wireguard"];
const MAX_MTU: u32 = 9000;
const MIN_MTU: u32 = 576;
const MAX_URL: usize = 512;
const HOTSPOT_ID: &str = "Rot hotspot";
pub const HOTSPOT_PASSWORD_MIN: usize = 12;
const HOTSPOT_PASSWORD_MAX: usize = 63;
const HOTSPOT_PASSWORD_LEN: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnError {
    #[error("{0:?} is not an IP address")]
    Ip(String),
    #[error("{0:?} is not an address with a prefix, such as 192.168.1.20/24")]
    Cidr(String),
    #[error("a manual {0} address is needed, with a prefix")]
    NeedsAddress(&'static str),
    #[error("{0:?} is not a {1} address")]
    Gateway(String, &'static str),
    #[error("the gateway {gateway} is not inside the network {network}")]
    GatewayOutside { gateway: IpAddr, network: String },
    #[error("{0:?} is not a valid MTU (576 to 9000)")]
    Mtu(String),
    #[error("{0:?} is not a web address (http:// or https://)")]
    Pac(String),
    #[error(
        "the hotspot password must be {HOTSPOT_PASSWORD_MIN} to {HOTSPOT_PASSWORD_MAX} characters"
    )]
    HotspotPassword,
    #[error("give the hotspot a name of 1 to 32 bytes")]
    HotspotName,
    #[error(transparent)]
    Unknown(#[from] UnknownName),
    #[error("NetworkManager: {0}")]
    Bus(String),
    #[error("that connection no longer exists")]
    Gone,
}

named_enum!(Metered, "data use setting", {
    Unknown => "auto", "Decide automatically";
    Yes => "yes", "Metered (limited data)";
    No => "no", "Not metered";
});

named_enum!(Mac, "hardware address policy", {
    Permanent => "permanent", "Use the hardware address";
    Random => "random", "A new random address each connection";
    Stable => "stable", "A random address that stays the same for this network";
});

named_enum!(Method, "address method", {
    Auto => "auto", "Automatic";
    Manual => "manual", "Manual";
    Disabled => "disabled", "Off";
});

impl Metered {
    fn nm(self) -> i32 {
        match self {
            Metered::Unknown => 0,
            Metered::Yes => 1,
            Metered::No => 2,
        }
    }

    fn from_nm(v: i32) -> Metered {
        match v {
            1 | 3 => Metered::Yes,
            2 | 4 => Metered::No,
            _ => Metered::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ip {
    Auto,
    Manual {
        address: Cidr,
        gateway: Option<IpAddr>,
    },
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Props {
    pub autoconnect: bool,
    pub metered: Metered,
    pub ipv4: Ip,
    pub ipv6: Ip,
    pub dns: Vec<IpAddr>,
    pub mac: Mac,
    pub mtu: Option<u32>,
    pub pac: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    pub method: Method,
    pub address: String,
    pub gateway: String,
}

impl Family {
    pub fn of(ip: &Ip) -> Family {
        match ip {
            Ip::Auto => Family {
                method: Method::Auto,
                address: String::new(),
                gateway: String::new(),
            },
            Ip::Disabled => Family {
                method: Method::Disabled,
                address: String::new(),
                gateway: String::new(),
            },
            Ip::Manual { address, gateway } => Family {
                method: Method::Manual,
                address: address.text(),
                gateway: gateway.map(|g| g.to_string()).unwrap_or_default(),
            },
        }
    }

    fn build(&self, v6: bool) -> Result<Ip, ConnError> {
        let name = if v6 { "IPv6" } else { "IPv4" };
        match self.method {
            Method::Auto => Ok(Ip::Auto),
            Method::Disabled => Ok(Ip::Disabled),
            Method::Manual => {
                let address: Cidr = self
                    .address
                    .parse()
                    .map_err(|_| ConnError::Cidr(self.address.clone()))?;
                if address.addr.is_ipv6() != v6 {
                    return Err(ConnError::NeedsAddress(name));
                }
                let gateway = match self.gateway.trim() {
                    "" => None,
                    g => {
                        let gw = g
                            .parse::<IpAddr>()
                            .ok()
                            .filter(|a| a.is_ipv6() == v6)
                            .ok_or_else(|| ConnError::Gateway(g.to_string(), name))?;
                        if !address.contains(gw) && !(v6 && is_link_local(gw)) {
                            return Err(ConnError::GatewayOutside {
                                gateway: gw,
                                network: address.text(),
                            });
                        }
                        Some(gw)
                    }
                };
                Ok(Ip::Manual { address, gateway })
            }
        }
    }
}

fn is_link_local(a: IpAddr) -> bool {
    matches!(a, IpAddr::V6(v) if v.segments().first().is_some_and(|s| s & 0xffc0 == 0xfe80))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub autoconnect: bool,
    pub metered: Metered,
    pub ipv4: Family,
    pub ipv6: Family,
    pub dns: String,
    pub mac: Mac,
    pub mtu: String,
    pub pac: String,
}

impl Draft {
    pub fn of(p: &Props) -> Draft {
        Draft {
            autoconnect: p.autoconnect,
            metered: p.metered,
            ipv4: Family::of(&p.ipv4),
            ipv6: Family::of(&p.ipv6),
            dns: p
                .dns
                .iter()
                .map(IpAddr::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            mac: p.mac,
            mtu: p.mtu.map(|m| m.to_string()).unwrap_or_default(),
            pac: p.pac.clone().unwrap_or_default(),
        }
    }

    pub fn build(&self) -> Result<Props, ConnError> {
        let mtu = match self.mtu.trim() {
            "" => None,
            m => Some(
                m.parse::<u32>()
                    .ok()
                    .filter(|v| (MIN_MTU..=MAX_MTU).contains(v))
                    .ok_or_else(|| ConnError::Mtu(m.to_string()))?,
            ),
        };
        let pac = Some(self.pac.trim().to_string()).filter(|p| !p.is_empty());
        if let Some(p) = &pac
            && (p.len() > MAX_URL || !(p.starts_with("http://") || p.starts_with("https://")))
        {
            return Err(ConnError::Pac(p.clone()));
        }
        Ok(Props {
            autoconnect: self.autoconnect,
            metered: self.metered,
            ipv4: self.ipv4.build(false)?,
            ipv6: self.ipv6.build(true)?,
            dns: list(&self.dns, |t| ConnError::Ip(t.into()))?,
            mac: self.mac,
            mtu,
            pac,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub uuid: String,
    pub name: String,
    pub wifi: bool,
    pub props: Props,
}

fn read_ip(s: &Dict, group: &str) -> (Ip, Vec<IpAddr>) {
    let Some(sec) = s.get(group) else {
        return (Ip::Auto, Vec::new());
    };
    let dns: Vec<String> = number(sec, "dns-data").unwrap_or_default();
    let dns = dns.iter().filter_map(|d| d.parse().ok()).collect();
    let ip = match text(sec, "method").as_deref() {
        Some("manual") => (|| {
            let data: Vec<HashMap<String, OwnedValue>> = number(sec, "address-data")?;
            let first = data.first()?;
            let addr: IpAddr = text(first, "address")?.parse().ok()?;
            let prefix: u32 = number(first, "prefix")?;
            Some(Ip::Manual {
                address: Cidr {
                    addr,
                    prefix: u8::try_from(prefix).ok()?,
                },
                gateway: text(sec, "gateway").and_then(|g| g.parse().ok()),
            })
        })()
        .unwrap_or(Ip::Auto),
        Some("disabled" | "ignore") => Ip::Disabled,
        _ => Ip::Auto,
    };
    (ip, dns)
}

fn read_props(s: &Dict) -> Option<(Props, bool)> {
    let head = s.get("connection")?;
    let wifi = match text(head, "type")?.as_str() {
        "802-11-wireless" => true,
        "802-3-ethernet" => false,
        _ => return None,
    };
    let link = s.get(if wifi {
        "802-11-wireless"
    } else {
        "802-3-ethernet"
    });
    let (ipv4, mut dns) = read_ip(s, "ipv4");
    let (ipv6, dns6) = read_ip(s, "ipv6");
    dns.extend(dns6);
    let mac = match link.and_then(|l| text(l, "cloned-mac-address")).as_deref() {
        Some("random") => Mac::Random,
        Some("stable") => Mac::Stable,
        _ => Mac::Permanent,
    };
    Some((
        Props {
            autoconnect: number(head, "autoconnect").unwrap_or(true),
            metered: Metered::from_nm(number(head, "metered").unwrap_or(0)),
            ipv4,
            ipv6,
            dns,
            mac,
            mtu: link
                .and_then(|l| number::<u32>(l, "mtu"))
                .filter(|m| *m > 0),
            pac: s
                .get("proxy")
                .filter(|p| number::<i32>(p, "method") == Some(1))
                .and_then(|p| text(p, "pac-url")),
        },
        wifi,
    ))
}

async fn connections(conn: &Connection) -> zbus::Result<Vec<(OwnedObjectPath, Dict)>> {
    let settings = proxy(conn, SETTINGS_PATH, I_SETTINGS).await?;
    let list: Vec<OwnedObjectPath> = settings.call("ListConnections", &()).await?;
    let mut out = Vec::new();
    for p in list {
        let c = proxy(conn, p.as_str(), I_CONNECTION).await?;
        if let Ok(s) = c.call::<_, _, Dict>("GetSettings", &()).await {
            out.push((p, s));
        }
    }
    Ok(out)
}

fn is_ap(s: &Dict) -> bool {
    s.get("802-11-wireless")
        .and_then(|w| text(w, "mode"))
        .as_deref()
        == Some("ap")
}

pub async fn saved(conn: &Connection) -> zbus::Result<Vec<Saved>> {
    let mut out = Vec::new();
    for (_, s) in connections(conn).await? {
        let Some((props, wifi)) = read_props(&s) else {
            continue;
        };
        if is_ap(&s) {
            continue;
        }
        if let Some(head) = s.get("connection")
            && let (Some(uuid), Some(name)) = (text(head, "uuid"), text(head, "id"))
        {
            out.push(Saved {
                uuid,
                name,
                wifi,
                props,
            });
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    Ok(out)
}

fn put<'a>(d: &mut Dict, group: &str, key: &str, v: impl Into<Value<'a>>) -> Result<(), ConnError> {
    let owned = OwnedValue::try_from(v.into()).map_err(|e| ConnError::Bus(e.to_string()))?;
    d.entry(group.to_string())
        .or_default()
        .insert(key.to_string(), owned);
    Ok(())
}

fn drop_keys(d: &mut Dict, group: &str, keys: &[&str]) {
    if let Some(g) = d.get_mut(group) {
        g.retain(|k, _| !keys.contains(&k.as_str()));
    }
}

fn edit_ip(d: &mut Dict, group: &str, ip: &Ip, dns: &[IpAddr], v6: bool) -> Result<(), ConnError> {
    let stale = ["address-data", "addresses", "gateway"];
    match ip {
        Ip::Auto => {
            put(d, group, "method", "auto")?;
            drop_keys(d, group, &stale);
        }
        Ip::Disabled => {
            put(d, group, "method", "disabled")?;
            drop_keys(d, group, &stale);
        }
        Ip::Manual { address, gateway } => {
            put(d, group, "method", "manual")?;
            drop_keys(d, group, &["addresses"]);
            let data: Vec<HashMap<String, Value<'static>>> = vec![HashMap::from([
                ("address".to_string(), Value::from(address.addr.to_string())),
                ("prefix".to_string(), Value::from(u32::from(address.prefix))),
            ])];
            put(d, group, "address-data", data)?;
            match gateway {
                Some(g) => put(d, group, "gateway", g.to_string())?,
                None => drop_keys(d, group, &["gateway"]),
            }
        }
    }
    let servers: Vec<String> = dns
        .iter()
        .filter(|a| a.is_ipv6() == v6)
        .map(IpAddr::to_string)
        .collect();
    drop_keys(d, group, &["dns"]);
    if servers.is_empty() {
        drop_keys(d, group, &["dns-data", "ignore-auto-dns"]);
    } else {
        put(d, group, "dns-data", servers)?;
        put(d, group, "ignore-auto-dns", true)?;
    }
    Ok(())
}

fn edit(d: &mut Dict, p: &Props) -> Result<(), ConnError> {
    let link = match d.get("connection").and_then(|h| text(h, "type")).as_deref() {
        Some("802-11-wireless") => "802-11-wireless",
        _ => "802-3-ethernet",
    };
    put(d, "connection", "autoconnect", p.autoconnect)?;
    put(d, "connection", "metered", p.metered.nm())?;
    match p.mac {
        Mac::Permanent => drop_keys(d, link, &["cloned-mac-address"]),
        other => put(d, link, "cloned-mac-address", other.name())?,
    }
    match p.mtu {
        Some(m) => put(d, link, "mtu", m)?,
        None => drop_keys(d, link, &["mtu"]),
    }
    edit_ip(d, "ipv4", &p.ipv4, &p.dns, false)?;
    edit_ip(d, "ipv6", &p.ipv6, &p.dns, true)?;
    match &p.pac {
        Some(url) => {
            put(d, "proxy", "method", 1i32)?;
            put(d, "proxy", "pac-url", url.clone())?;
        }
        None => {
            put(d, "proxy", "method", 0i32)?;
            drop_keys(d, "proxy", &["pac-url"]);
        }
    }
    Ok(())
}

pub async fn apply(conn: &Connection, uuid: &str, p: &Props) -> Result<(), ConnError> {
    let bus = |e: zbus::Error| ConnError::Bus(e.to_string());
    let settings = proxy(conn, SETTINGS_PATH, I_SETTINGS).await.map_err(bus)?;
    let path: OwnedObjectPath = settings
        .call("GetConnectionByUuid", &(uuid,))
        .await
        .map_err(|_| ConnError::Gone)?;
    let c = proxy(conn, path.as_str(), I_CONNECTION)
        .await
        .map_err(bus)?;
    let mut current: Dict = c.call("GetSettings", &()).await.map_err(bus)?;
    for name in SECRET_SETTINGS {
        if current.contains_key(*name)
            && let Ok(got) = c.call::<_, _, Dict>("GetSecrets", &(*name,)).await
        {
            for (group, values) in got {
                current.entry(group).or_default().extend(values);
            }
        }
    }
    edit(&mut current, p)?;
    c.call::<_, _, ()>("Update", &(current,)).await.map_err(bus)
}

pub fn generate_password() -> Option<Secret> {
    rot_sys::secret::random_password(HOTSPOT_PASSWORD_LEN)
}

pub fn drops_uplink(state: &NetState) -> bool {
    let up = |kind| {
        state
            .devices
            .iter()
            .any(|d| d.kind == kind && d.state == DevState::Connected)
    };
    up(DevKind::Wifi) && !up(DevKind::Ethernet)
}

pub fn hotspot_settings(ssid: &str, password: &Secret) -> Result<Settings, ConnError> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err(ConnError::HotspotName);
    }
    let n = password.expose().len();
    if !(HOTSPOT_PASSWORD_MIN..=HOTSPOT_PASSWORD_MAX).contains(&n) {
        return Err(ConnError::HotspotPassword);
    }
    let strings = |v: &str| Value::from(vec![v.to_string()]);
    Ok(Settings::from([
        (
            "connection",
            Section::from([
                ("type", Value::from("802-11-wireless")),
                ("id", Value::from(HOTSPOT_ID)),
                ("autoconnect", Value::from(false)),
                (
                    "permissions",
                    Value::from(vec![format!("user:{}:", current_user())]),
                ),
            ]),
        ),
        (
            "802-11-wireless",
            Section::from([
                ("ssid", Value::from(ssid.as_bytes().to_vec())),
                ("mode", Value::from("ap")),
                ("band", Value::from("bg")),
            ]),
        ),
        (
            "802-11-wireless-security",
            Section::from([
                ("key-mgmt", Value::from("wpa-psk")),
                ("psk", Value::from(password.expose().to_string())),
                ("proto", strings("rsn")),
                ("pairwise", strings("ccmp")),
                ("group", strings("ccmp")),
            ]),
        ),
        ("ipv4", Section::from([("method", Value::from("shared"))])),
        ("ipv6", Section::from([("method", Value::from("ignore"))])),
    ]))
}

pub async fn hotspot(
    conn: &Connection,
    device: &str,
    ssid: &str,
    password: &Secret,
) -> Result<(), ConnError> {
    let bus = |e: zbus::Error| ConnError::Bus(e.to_string());
    let settings = hotspot_settings(ssid, password)?;
    for (path, s) in connections(conn).await.map_err(bus)? {
        if s.get("connection").and_then(|h| text(h, "id")).as_deref() == Some(HOTSPOT_ID) {
            proxy(conn, path.as_str(), I_CONNECTION)
                .await
                .map_err(bus)?
                .call::<_, _, ()>("Delete", &())
                .await
                .map_err(bus)?;
        }
    }
    let nm = proxy(conn, NM_PATH, I_NM).await.map_err(bus)?;
    let dev = OwnedObjectPath::try_from(device).map_err(|e| ConnError::Bus(e.to_string()))?;
    let none = OwnedObjectPath::try_from("/").map_err(|e| ConnError::Bus(e.to_string()))?;
    nm.call::<_, _, (OwnedObjectPath, OwnedObjectPath)>(
        "AddAndActivateConnection",
        &(settings, dev, none),
    )
    .await
    .map(|_| ())
    .map_err(bus)
}
