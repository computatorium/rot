use std::collections::HashMap;
use std::net::IpAddr;
use std::str::FromStr;

use rot_sys::secret::Secret;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::nm::{I_CONNECTION, I_NM, I_SETTINGS, NM_PATH, SETTINGS_PATH, proxy};
use crate::nm_eap::Section;
use crate::nm_vpn::{Cidr, list};

type Dict = HashMap<String, HashMap<String, OwnedValue>>;

const SECRET_SETTINGS: &[&str] = &["802-11-wireless-security", "802-1x", "vpn", "wireguard"];
const MAX_MTU: u32 = 9000;
const MIN_MTU: u32 = 576;
const MAX_URL: usize = 512;
const HOTSPOT_PASSWORD_MIN: usize = 8;
const HOTSPOT_PASSWORD_MAX: usize = 63;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnError {
    #[error("{0:?} is not an IP address")]
    Ip(String),
    #[error("{0:?} is not an address with a prefix, such as 192.168.1.20/24")]
    Cidr(String),
    #[error("a manual address needs an IPv4 address with a prefix, such as 192.168.1.20/24")]
    NeedsAddress,
    #[error("the gateway {0:?} is not an IPv4 address")]
    Gateway(String),
    #[error("{0:?} is not a valid MTU (576 to 9000)")]
    Mtu(String),
    #[error("{0:?} is not a web address (http:// or https://)")]
    Pac(String),
    #[error("the hotspot password must be {HOTSPOT_PASSWORD_MIN} to {HOTSPOT_PASSWORD_MAX} characters")]
    HotspotPassword,
    #[error("give the hotspot a name of 1 to 32 bytes")]
    HotspotName,
    #[error("{0} is not a known {1}")]
    Unknown(String, &'static str),
    #[error("NetworkManager: {0}")]
    Bus(String),
    #[error("that connection no longer exists")]
    Gone,
}

macro_rules! choice {
    ($ty:ident, $what:literal, { $($v:ident => $name:literal, $label:literal, $nm:expr;)+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $ty { $($v),+ }
        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$v),+];
            pub fn name(self) -> &'static str { match self { $($ty::$v => $name),+ } }
            pub fn label(self) -> &'static str { match self { $($ty::$v => $label),+ } }
        }
        impl FromStr for $ty {
            type Err = ConnError;
            fn from_str(s: &str) -> Result<$ty, ConnError> {
                $ty::ALL.iter().copied().find(|v| v.name().eq_ignore_ascii_case(s.trim()))
                    .ok_or_else(|| ConnError::Unknown(s.to_string(), $what))
            }
        }
    };
}

choice!(Metered, "metered setting", {
    Unknown => "auto", "Decide automatically", 0;
    Yes => "yes", "Metered (limited data)", 1;
    No => "no", "Not metered", 2;
});

choice!(Mac, "MAC address policy", {
    Permanent => "permanent", "Use the hardware address", 0;
    Random => "random", "A new random address each connection", 0;
    Stable => "stable", "A random address that stays the same for this network", 0;
});

choice!(Method, "IPv4 method", {
    Auto => "auto", "Automatic (DHCP)", 0;
    Manual => "manual", "Manual", 0;
    Disabled => "disabled", "Off", 0;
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
pub enum Ipv4 {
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
    pub ipv4: Ipv4,
    pub dns: Vec<IpAddr>,
    pub mac: Mac,
    pub mtu: Option<u32>,
    pub pac: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub autoconnect: bool,
    pub metered: Metered,
    pub method: Method,
    pub address: String,
    pub gateway: String,
    pub dns: String,
    pub mac: Mac,
    pub mtu: String,
    pub pac: String,
}

impl Draft {
    pub fn of(p: &Props) -> Draft {
        let (method, address, gateway) = match &p.ipv4 {
            Ipv4::Auto => (Method::Auto, String::new(), String::new()),
            Ipv4::Disabled => (Method::Disabled, String::new(), String::new()),
            Ipv4::Manual { address, gateway } => (
                Method::Manual,
                address.text(),
                gateway.map(|g| g.to_string()).unwrap_or_default(),
            ),
        };
        Draft {
            autoconnect: p.autoconnect,
            metered: p.metered,
            method,
            address,
            gateway,
            dns: p.dns.iter().map(IpAddr::to_string).collect::<Vec<_>>().join(", "),
            mac: p.mac,
            mtu: p.mtu.map(|m| m.to_string()).unwrap_or_default(),
            pac: p.pac.clone().unwrap_or_default(),
        }
    }

    pub fn build(&self) -> Result<Props, ConnError> {
        let ipv4 = match self.method {
            Method::Auto => Ipv4::Auto,
            Method::Disabled => Ipv4::Disabled,
            Method::Manual => {
                let address: Cidr = self
                    .address
                    .parse()
                    .map_err(|_| ConnError::Cidr(self.address.clone()))?;
                if !address.addr.is_ipv4() {
                    return Err(ConnError::NeedsAddress);
                }
                let gateway = match self.gateway.trim() {
                    "" => None,
                    g => Some(
                        g.parse::<IpAddr>()
                            .ok()
                            .filter(IpAddr::is_ipv4)
                            .ok_or_else(|| ConnError::Gateway(g.to_string()))?,
                    ),
                };
                Ipv4::Manual { address, gateway }
            }
        };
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
            ipv4,
            dns: list(&self.dns, |t| crate::nm_vpn::VpnError::BadIp(t.into()))
                .map_err(|_| ConnError::Ip(self.dns.clone()))?,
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

fn text(v: &HashMap<String, OwnedValue>, k: &str) -> Option<String> {
    String::try_from(v.get(k)?.try_clone().ok()?).ok()
}

fn number<T: TryFrom<OwnedValue>>(v: &HashMap<String, OwnedValue>, k: &str) -> Option<T> {
    T::try_from(v.get(k)?.try_clone().ok()?).ok()
}

fn read_props(s: &Dict) -> Option<(Props, bool)> {
    let head = s.get("connection")?;
    let wifi = match text(head, "type")?.as_str() {
        "802-11-wireless" => true,
        "802-3-ethernet" => false,
        _ => return None,
    };
    let link = s.get(if wifi { "802-11-wireless" } else { "802-3-ethernet" });
    let ip4 = s.get("ipv4");
    let ipv4 = match ip4.and_then(|i| text(i, "method")).as_deref() {
        Some("manual") => ip4
            .and_then(|i| {
                let data: Vec<HashMap<String, OwnedValue>> = number(i, "address-data")?;
                let first = data.first()?;
                let addr: IpAddr = text(first, "address")?.parse().ok()?;
                let prefix: u32 = number(first, "prefix")?;
                Some(Ipv4::Manual {
                    address: Cidr {
                        addr,
                        prefix: u8::try_from(prefix).ok()?,
                    },
                    gateway: text(i, "gateway").and_then(|g| g.parse().ok()),
                })
            })
            .unwrap_or(Ipv4::Auto),
        Some("disabled") => Ipv4::Disabled,
        _ => Ipv4::Auto,
    };
    let dns: Vec<String> = ip4.and_then(|i| number(i, "dns-data")).unwrap_or_default();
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
            dns: dns.iter().filter_map(|d| d.parse().ok()).collect(),
            mac,
            mtu: link.and_then(|l| number::<u32>(l, "mtu")).filter(|m| *m > 0),
            pac: s
                .get("proxy")
                .filter(|p| number::<i32>(p, "method") == Some(1))
                .and_then(|p| text(p, "pac-url")),
        },
        wifi,
    ))
}

pub async fn saved(conn: &Connection) -> zbus::Result<Vec<Saved>> {
    let settings = proxy(conn, SETTINGS_PATH, I_SETTINGS).await?;
    let list: Vec<OwnedObjectPath> = settings.call("ListConnections", &()).await?;
    let mut out = Vec::new();
    for p in list {
        let c = proxy(conn, p.as_str(), I_CONNECTION).await?;
        let Ok(s) = c.call::<_, _, Dict>("GetSettings", &()).await else {
            continue;
        };
        let Some((props, wifi)) = read_props(&s) else {
            continue;
        };
        let Some(head) = s.get("connection") else {
            continue;
        };
        if let (Some(uuid), Some(name)) = (text(head, "uuid"), text(head, "id")) {
            if s.get("802-11-wireless")
                .and_then(|w| text(w, "mode"))
                .as_deref()
                == Some("ap")
            {
                continue;
            }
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

fn dns_of(dns: &[IpAddr], v6: bool) -> Vec<String> {
    dns.iter()
        .filter(|d| d.is_ipv6() == v6)
        .map(IpAddr::to_string)
        .collect()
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
    match &p.ipv4 {
        Ipv4::Auto => {
            put(d, "ipv4", "method", "auto")?;
            drop_keys(d, "ipv4", &["address-data", "addresses", "gateway"]);
        }
        Ipv4::Disabled => {
            put(d, "ipv4", "method", "disabled")?;
            drop_keys(d, "ipv4", &["address-data", "addresses", "gateway"]);
        }
        Ipv4::Manual { address, gateway } => {
            put(d, "ipv4", "method", "manual")?;
            drop_keys(d, "ipv4", &["addresses"]);
            let data: Vec<HashMap<String, Value<'static>>> = vec![HashMap::from([
                ("address".to_string(), Value::from(address.addr.to_string())),
                ("prefix".to_string(), Value::from(u32::from(address.prefix))),
            ])];
            put(d, "ipv4", "address-data", data)?;
            match gateway {
                Some(g) => put(d, "ipv4", "gateway", g.to_string())?,
                None => drop_keys(d, "ipv4", &["gateway"]),
            }
        }
    }
    for (group, v6) in [("ipv4", false), ("ipv6", true)] {
        let servers = dns_of(&p.dns, v6);
        drop_keys(d, group, &["dns"]);
        if servers.is_empty() {
            drop_keys(d, group, &["dns-data", "ignore-auto-dns"]);
        } else {
            put(d, group, "dns-data", servers)?;
            put(d, group, "ignore-auto-dns", true)?;
        }
    }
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
    let c = proxy(conn, path.as_str(), I_CONNECTION).await.map_err(bus)?;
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

pub fn hotspot_settings(ssid: &str, password: &Secret) -> Result<HashMap<&'static str, Section>, ConnError> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err(ConnError::HotspotName);
    }
    let n = password.expose().len();
    if !(HOTSPOT_PASSWORD_MIN..=HOTSPOT_PASSWORD_MAX).contains(&n) {
        return Err(ConnError::HotspotPassword);
    }
    Ok(HashMap::from([
        (
            "connection",
            Section::from([
                ("type", Value::from("802-11-wireless")),
                ("id", Value::from(format!("Hotspot {ssid}"))),
                ("autoconnect", Value::from(false)),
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
            ]),
        ),
        (
            "ipv4",
            Section::from([("method", Value::from("shared"))]),
        ),
        (
            "ipv6",
            Section::from([("method", Value::from("ignore"))]),
        ),
    ]))
}

pub async fn hotspot(conn: &Connection, device: &str, ssid: &str, password: &Secret) -> Result<(), ConnError> {
    let bus = |e: zbus::Error| ConnError::Bus(e.to_string());
    let settings = hotspot_settings(ssid, password)?;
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
