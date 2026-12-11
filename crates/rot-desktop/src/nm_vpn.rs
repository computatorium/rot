use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use rot_sys::secret::Secret;
use zbus::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

use crate::nm::proxy;
use crate::nm_eap::Section;

const PLUGIN_DIR: &str = "/usr/lib/NetworkManager/VPN";
const MAX_NAME: usize = 64;
const MAX_HOST: usize = 253;
const IFACE_MAX: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VpnError {
    #[error(
        "{kind} needs the NetworkManager plugin, which is not installed. Install the optional group {group} from Software, or run `rot group add {group}`, then try again"
    )]
    MissingPlugin {
        kind: &'static str,
        group: &'static str,
    },
    #[error("give the connection a name (up to {MAX_NAME} characters)")]
    NoName,
    #[error("{0:?} is not a valid server address (a host name or IP address, with no spaces)")]
    BadHost(String),
    #[error("{0:?} is not a valid port (1 to 65535)")]
    BadPort(String),
    #[error("{0:?} is not an IP address")]
    BadIp(String),
    #[error("{0:?} is not an address with a prefix, such as 10.0.0.2/24")]
    BadCidr(String),
    #[error("{what} is not a valid WireGuard key (44 characters of base64)")]
    BadKey { what: &'static str },
    #[error("{0} is not an existing file; choose it with the file picker")]
    NotAFile(String),
    #[error("{0} is needed")]
    Missing(&'static str),
    #[error("{0:?} is not a number")]
    BadNumber(String),
    #[error("{0} is not a known {1}")]
    Unknown(String, &'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    WireGuard,
    OpenVpn,
    OpenConnect,
    Ipsec,
}

impl Kind {
    pub const ALL: &'static [Kind] = &[Kind::WireGuard, Kind::OpenVpn, Kind::OpenConnect, Kind::Ipsec];

    pub fn name(self) -> &'static str {
        match self {
            Kind::WireGuard => "wireguard",
            Kind::OpenVpn => "openvpn",
            Kind::OpenConnect => "openconnect",
            Kind::Ipsec => "ipsec",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::WireGuard => "WireGuard",
            Kind::OpenVpn => "OpenVPN",
            Kind::OpenConnect => "OpenConnect (AnyConnect, GlobalProtect, Pulse)",
            Kind::Ipsec => "IPsec/IKEv2 (strongSwan)",
        }
    }

    pub fn group(self) -> Option<&'static str> {
        match self {
            Kind::WireGuard => None,
            Kind::OpenVpn => Some("vpn-openvpn"),
            Kind::OpenConnect => Some("vpn-openconnect"),
            Kind::Ipsec => Some("vpn-ipsec"),
        }
    }

    fn service(self) -> Option<(&'static str, &'static str)> {
        match self {
            Kind::WireGuard => None,
            Kind::OpenVpn => Some(("org.freedesktop.NetworkManager.openvpn", "nm-openvpn-service.name")),
            Kind::OpenConnect => Some((
                "org.freedesktop.NetworkManager.openconnect",
                "nm-openconnect-service.name",
            )),
            Kind::Ipsec => Some((
                "org.freedesktop.NetworkManager.strongswan",
                "nm-strongswan-service.name",
            )),
        }
    }

    pub fn installed(self) -> bool {
        self.service()
            .is_none_or(|(_, file)| Path::new(PLUGIN_DIR).join(file).is_file())
    }

    pub fn require_plugin(self) -> Result<(), VpnError> {
        match (self.installed(), self.group()) {
            (false, Some(group)) => Err(VpnError::MissingPlugin {
                kind: self.label(),
                group,
            }),
            _ => Ok(()),
        }
    }
}

impl FromStr for Kind {
    type Err = VpnError;

    fn from_str(s: &str) -> Result<Kind, VpnError> {
        Kind::ALL
            .iter()
            .copied()
            .find(|k| k.name().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| VpnError::Unknown(s.to_string(), "VPN type"))
    }
}

macro_rules! simple_enum {
    ($ty:ident, $what:literal, { $($v:ident => $name:literal, $label:literal, $nm:literal;)+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $ty { $($v),+ }

        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$v),+];
            pub fn name(self) -> &'static str { match self { $($ty::$v => $name),+ } }
            pub fn label(self) -> &'static str { match self { $($ty::$v => $label),+ } }
            fn nm(self) -> &'static str { match self { $($ty::$v => $nm),+ } }
        }

        impl FromStr for $ty {
            type Err = VpnError;
            fn from_str(s: &str) -> Result<$ty, VpnError> {
                $ty::ALL.iter().copied().find(|v| v.name().eq_ignore_ascii_case(s.trim()))
                    .ok_or_else(|| VpnError::Unknown(s.to_string(), $what))
            }
        }
    };
}

simple_enum!(Protocol, "OpenConnect protocol", {
    AnyConnect => "anyconnect", "Cisco AnyConnect", "anyconnect";
    GlobalProtect => "globalprotect", "Palo Alto GlobalProtect", "gp";
    Pulse => "pulse", "Pulse Connect Secure", "pulse";
});

simple_enum!(OpenVpnAuth, "OpenVPN authentication", {
    Password => "password", "User name and password", "password";
    Certificate => "certificate", "Certificate", "tls";
    Both => "both", "Certificate, user name and password", "password-tls";
});

simple_enum!(IpsecAuth, "IPsec authentication", {
    Eap => "eap", "User name and password (EAP)", "eap";
    Key => "key", "Certificate and private key", "key";
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl FromStr for Cidr {
    type Err = VpnError;

    fn from_str(s: &str) -> Result<Cidr, VpnError> {
        let bad = || VpnError::BadCidr(s.to_string());
        let (a, p) = s.trim().split_once('/').ok_or_else(bad)?;
        let addr: IpAddr = a.parse().map_err(|_| bad())?;
        let prefix: u8 = p.parse().map_err(|_| bad())?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        if prefix > max {
            return Err(bad());
        }
        Ok(Cidr { addr, prefix })
    }
}

impl Cidr {
    pub fn text(self) -> String {
        format!("{}/{}", self.addr, self.prefix)
    }
}

pub fn list<T: FromStr>(text: &str, bad: impl Fn(&str) -> VpnError) -> Result<Vec<T>, VpnError> {
    text.split([',', ' ', '\n'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().map_err(|_| bad(t)))
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub kind: Kind,
    pub name: String,
    pub server: String,
    pub port: String,
    pub username: String,
    pub ca: String,
    pub cert: String,
    pub key: String,
    pub tcp: bool,
    pub openvpn_auth: OpenVpnAuth,
    pub protocol: Protocol,
    pub ipsec_auth: IpsecAuth,
    pub addresses: String,
    pub dns: String,
    pub allowed_ips: String,
    pub mtu: String,
    pub private_key: Secret,
    pub peer_key: String,
    pub preshared_key: Secret,
}

impl Draft {
    pub fn new(kind: Kind) -> Draft {
        Draft {
            kind,
            name: String::new(),
            server: String::new(),
            port: String::new(),
            username: String::new(),
            ca: String::new(),
            cert: String::new(),
            key: String::new(),
            tcp: false,
            openvpn_auth: OpenVpnAuth::Password,
            protocol: Protocol::AnyConnect,
            ipsec_auth: IpsecAuth::Eap,
            addresses: String::new(),
            dns: String::new(),
            allowed_ips: "0.0.0.0/0, ::/0".into(),
            mtu: String::new(),
            private_key: Secret::default(),
            peer_key: String::new(),
            preshared_key: Secret::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub name: String,
    pub kind: Config,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Config {
    WireGuard {
        private_key: Secret,
        addresses: Vec<Cidr>,
        dns: Vec<IpAddr>,
        mtu: Option<u32>,
        peer_key: String,
        preshared_key: Option<Secret>,
        endpoint: String,
        allowed_ips: Vec<Cidr>,
    },
    OpenVpn {
        server: String,
        port: Option<u16>,
        tcp: bool,
        auth: OpenVpnAuth,
        username: String,
        ca: Option<PathBuf>,
        cert: Option<PathBuf>,
        key: Option<PathBuf>,
    },
    OpenConnect {
        gateway: String,
        protocol: Protocol,
        username: String,
    },
    Ipsec {
        gateway: String,
        auth: IpsecAuth,
        username: String,
        ca: Option<PathBuf>,
        cert: Option<PathBuf>,
        key: Option<PathBuf>,
    },
}

fn host(text: &str) -> Result<String, VpnError> {
    let t = text.trim();
    let ok = !t.is_empty()
        && t.len() <= MAX_HOST
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_' | '[' | ']'));
    ok.then(|| t.to_string())
        .ok_or_else(|| VpnError::BadHost(t.to_string()))
}

fn port(text: &str) -> Result<Option<u16>, VpnError> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<u16>() {
        Ok(p) if p > 0 => Ok(Some(p)),
        _ => Err(VpnError::BadPort(t.to_string())),
    }
}

fn file(text: &str, what: &'static str) -> Result<PathBuf, VpnError> {
    let t = text.trim();
    if t.is_empty() {
        return Err(VpnError::Missing(what));
    }
    let p = Path::new(t);
    if p.is_absolute() && p.is_file() {
        Ok(p.to_path_buf())
    } else {
        Err(VpnError::NotAFile(t.to_string()))
    }
}

fn optional_file(text: &str, what: &'static str) -> Result<Option<PathBuf>, VpnError> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        file(text, what).map(Some)
    }
}

fn wg_key(text: &str, what: &'static str) -> Result<String, VpnError> {
    let t = text.trim();
    let ok = t.strip_suffix('=').is_some_and(|body| {
        body.len() == 43
            && body
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
    });
    ok.then(|| t.to_string()).ok_or(VpnError::BadKey { what })
}

fn interface_name(name: &str) -> String {
    let id: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(IFACE_MAX)
        .collect();
    if id.is_empty() { "wg0".into() } else { id }
}

impl Draft {
    pub fn build(self) -> Result<Spec, VpnError> {
        self.kind.require_plugin()?;
        let name = self.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(VpnError::NoName);
        }
        let username = self.username.trim().to_string();
        let kind = match self.kind {
            Kind::WireGuard => {
                let private_key = wg_key(self.private_key.expose(), "the private key")?;
                let endpoint = {
                    let h = host(&self.server)?;
                    match port(&self.port)? {
                        Some(p) => format!("{h}:{p}"),
                        None => return Err(VpnError::Missing("the server port")),
                    }
                };
                let addresses: Vec<Cidr> = list(&self.addresses, |t| VpnError::BadCidr(t.into()))?;
                if addresses.is_empty() {
                    return Err(VpnError::Missing("the tunnel address"));
                }
                let mtu = match self.mtu.trim() {
                    "" => None,
                    m => Some(
                        m.parse::<u32>()
                            .map_err(|_| VpnError::BadNumber(m.to_string()))?,
                    ),
                };
                Config::WireGuard {
                    private_key: Secret::new(private_key),
                    addresses,
                    dns: list(&self.dns, |t| VpnError::BadIp(t.into()))?,
                    mtu,
                    peer_key: wg_key(&self.peer_key, "the server public key")?,
                    preshared_key: Some(self.preshared_key)
                        .filter(|k| !k.is_empty())
                        .map(|k| wg_key(k.expose(), "the preshared key").map(|_| k))
                        .transpose()?,
                    endpoint,
                    allowed_ips: list(&self.allowed_ips, |t| VpnError::BadCidr(t.into()))?,
                }
            }
            Kind::OpenVpn => {
                let needs_user = self.openvpn_auth != OpenVpnAuth::Certificate;
                let needs_cert = self.openvpn_auth != OpenVpnAuth::Password;
                if needs_user && username.is_empty() {
                    return Err(VpnError::Missing("the user name"));
                }
                Config::OpenVpn {
                    server: host(&self.server)?,
                    port: port(&self.port)?,
                    tcp: self.tcp,
                    auth: self.openvpn_auth,
                    username,
                    ca: optional_file(&self.ca, "the CA certificate")?,
                    cert: if needs_cert {
                        Some(file(&self.cert, "the client certificate")?)
                    } else {
                        None
                    },
                    key: if needs_cert {
                        Some(file(&self.key, "the private key")?)
                    } else {
                        None
                    },
                }
            }
            Kind::OpenConnect => Config::OpenConnect {
                gateway: host(&self.server)?,
                protocol: self.protocol,
                username,
            },
            Kind::Ipsec => {
                let eap = self.ipsec_auth == IpsecAuth::Eap;
                if eap && username.is_empty() {
                    return Err(VpnError::Missing("the user name"));
                }
                Config::Ipsec {
                    gateway: host(&self.server)?,
                    auth: self.ipsec_auth,
                    username,
                    ca: optional_file(&self.ca, "the CA certificate")?,
                    cert: if eap { None } else { Some(file(&self.cert, "the client certificate")?) },
                    key: if eap { None } else { Some(file(&self.key, "the private key")?) },
                }
            }
        };
        Ok(Spec { name, kind })
    }
}

type Data = HashMap<String, String>;

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

const AGENT_OWNED: &str = "1";

fn vpn_section(service: &str, data: Data, secrets: Data) -> Section {
    Section::from([
        ("service-type", Value::from(service.to_string())),
        ("data", Value::from(data)),
        ("secrets", Value::from(secrets)),
    ])
}

fn ip_section(addresses: &[Cidr], dns: &[IpAddr], v6: bool) -> Section {
    let mine: Vec<&Cidr> = addresses.iter().filter(|a| a.addr.is_ipv6() == v6).collect();
    if mine.is_empty() {
        return Section::from([("method", Value::from("disabled".to_string()))]);
    }
    let data: Vec<HashMap<String, Value<'static>>> = mine
        .iter()
        .map(|a| {
            HashMap::from([
                ("address".to_string(), Value::from(a.addr.to_string())),
                ("prefix".to_string(), Value::from(u32::from(a.prefix))),
            ])
        })
        .collect();
    let servers: Vec<String> = dns
        .iter()
        .filter(|d| d.is_ipv6() == v6)
        .map(IpAddr::to_string)
        .collect();
    let mut s = Section::from([
        ("method", Value::from("manual".to_string())),
        ("address-data", Value::from(data)),
    ]);
    if !servers.is_empty() {
        s.insert("dns-data", Value::from(servers));
    }
    s
}

impl Spec {
    pub fn settings(&self) -> HashMap<&'static str, Section> {
        let mut out: HashMap<&'static str, Section> = HashMap::new();
        let mut head = Section::from([("id", Value::from(self.name.clone()))]);
        if matches!(self.kind, Config::WireGuard { .. }) {
            head.insert("type", Value::from("wireguard"));
            head.insert("interface-name", Value::from(interface_name(&self.name)));
        } else {
            head.insert("type", Value::from("vpn"));
        }
        out.insert("connection", head);
        match &self.kind {
            Config::WireGuard {
                private_key,
                addresses,
                dns,
                mtu,
                peer_key,
                preshared_key,
                endpoint,
                allowed_ips,
            } => {
                let mut peer: HashMap<String, Value<'static>> = HashMap::from([
                    ("public-key".to_string(), Value::from(peer_key.clone())),
                    ("endpoint".to_string(), Value::from(endpoint.clone())),
                    (
                        "allowed-ips".to_string(),
                        Value::from(allowed_ips.iter().map(|c| c.text()).collect::<Vec<_>>()),
                    ),
                ]);
                if let Some(k) = preshared_key {
                    peer.insert("preshared-key".into(), Value::from(k.expose().to_string()));
                    peer.insert("preshared-key-flags".into(), Value::from(0u32));
                }
                let mut wg = Section::from([
                    ("private-key", Value::from(private_key.expose().to_string())),
                    ("peers", Value::from(vec![peer])),
                ]);
                if let Some(m) = mtu {
                    wg.insert("mtu", Value::from(*m));
                }
                out.insert("wireguard", wg);
                out.insert("ipv4", ip_section(addresses, dns, false));
                out.insert("ipv6", ip_section(addresses, dns, true));
            }
            Config::OpenVpn {
                server,
                port,
                tcp,
                auth,
                username,
                ca,
                cert,
                key,
            } => {
                let mut d = Data::from([
                    ("remote".into(), server.clone()),
                    ("connection-type".into(), auth.nm().into()),
                ]);
                if let Some(p) = port {
                    d.insert("port".into(), p.to_string());
                }
                if *tcp {
                    d.insert("proto-tcp".into(), "yes".into());
                }
                if !username.is_empty() {
                    d.insert("username".into(), username.clone());
                }
                if *auth != OpenVpnAuth::Certificate {
                    d.insert("password-flags".into(), AGENT_OWNED.into());
                }
                for (k, v) in [("ca", ca), ("cert", cert), ("key", key)] {
                    if let Some(p) = v {
                        d.insert(k.into(), path_text(p));
                    }
                }
                out.insert(
                    "vpn",
                    vpn_section("org.freedesktop.NetworkManager.openvpn", d, Data::new()),
                );
            }
            Config::OpenConnect {
                gateway,
                protocol,
                username,
            } => {
                let mut d = Data::from([
                    ("gateway".into(), gateway.clone()),
                    ("protocol".into(), protocol.nm().into()),
                    ("cookie-flags".into(), AGENT_OWNED.into()),
                    ("gateway-flags".into(), AGENT_OWNED.into()),
                    ("gwcert-flags".into(), AGENT_OWNED.into()),
                ]);
                if !username.is_empty() {
                    d.insert("username".into(), username.clone());
                }
                out.insert(
                    "vpn",
                    vpn_section("org.freedesktop.NetworkManager.openconnect", d, Data::new()),
                );
            }
            Config::Ipsec {
                gateway,
                auth,
                username,
                ca,
                cert,
                key,
            } => {
                let mut d = Data::from([
                    ("address".into(), gateway.clone()),
                    ("method".into(), auth.nm().into()),
                    ("password-flags".into(), AGENT_OWNED.into()),
                ]);
                if !username.is_empty() {
                    d.insert("user".into(), username.clone());
                }
                for (k, v) in [("certificate", ca), ("usercert", cert), ("userkey", key)] {
                    if let Some(p) = v {
                        d.insert(k.into(), path_text(p));
                    }
                }
                out.insert(
                    "vpn",
                    vpn_section("org.freedesktop.NetworkManager.strongswan", d, Data::new()),
                );
            }
        }
        out
    }
}

pub async fn add(conn: &Connection, spec: &Spec) -> Result<(), String> {
    let settings = proxy(conn, crate::nm::SETTINGS_PATH, crate::nm::I_SETTINGS)
        .await
        .map_err(|e| format!("NetworkManager: {e}"))?;
    settings
        .call::<_, _, OwnedObjectPath>("AddConnection", &(spec.settings(),))
        .await
        .map(|_| ())
        .map_err(|e| format!("adding the VPN {}: {e}", spec.name))
}
