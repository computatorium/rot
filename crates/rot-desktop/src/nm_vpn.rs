use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use rot_sys::secret::Secret;
use zbus::Connection;
use zbus::zvariant::Value;

use crate::nm::{add_connection, current_user};
use crate::nm_types::{BadCidr, Cidr, Section, Settings, UnknownName, list, named_enum};

const PLUGIN_DIR: &str = "/usr/lib/NetworkManager/VPN";
const MAX_NAME: usize = 64;
const MAX_HOST: usize = 253;
const IFACE_MAX: usize = 15;
const IFACE_SLUG: usize = 9;
const DNS_PRIORITY: i32 = -100;
const AGENT_OWNED: &str = "1";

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
    #[error(transparent)]
    BadCidr(#[from] BadCidr),
    #[error("{what} is not a valid WireGuard key (44 characters of base64)")]
    BadKey { what: &'static str },
    #[error("{0} is not an existing file; choose it with the file picker")]
    NotAFile(String),
    #[error("{0} is needed")]
    Missing(&'static str),
    #[error("{0:?} is not a number")]
    BadNumber(String),
    #[error(transparent)]
    Unknown(#[from] UnknownName),
}

named_enum!(Kind, "VPN type", {
    WireGuard => "wireguard", "WireGuard";
    OpenVpn => "openvpn", "OpenVPN";
    Ipsec => "ipsec", "IPsec/IKEv2 (strongSwan)";
});

impl Kind {
    pub fn group(self) -> Option<&'static str> {
        match self {
            Kind::WireGuard => None,
            Kind::OpenVpn => Some("vpn-openvpn"),
            Kind::Ipsec => Some("vpn-ipsec"),
        }
    }

    fn service(self) -> Option<(&'static str, &'static str)> {
        match self {
            Kind::WireGuard => None,
            Kind::OpenVpn => Some((
                "org.freedesktop.NetworkManager.openvpn",
                "nm-openvpn-service.name",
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

named_enum!(OpenVpnAuth, "OpenVPN authentication", {
    Password => "password", "User name and password";
    Certificate => "certificate", "Certificate";
    Both => "both", "Certificate, user name and password";
});

impl OpenVpnAuth {
    fn nm(self) -> &'static str {
        match self {
            OpenVpnAuth::Password => "password",
            OpenVpnAuth::Certificate => "tls",
            OpenVpnAuth::Both => "password-tls",
        }
    }
}

named_enum!(IpsecAuth, "IPsec authentication", {
    Eap => "eap", "User name and password (EAP)";
    Key => "key", "Certificate and private key";
});

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub kind: Kind,
    pub name: String,
    pub all_users: bool,
    pub server: String,
    pub port: String,
    pub username: String,
    pub ca: String,
    pub cert: String,
    pub key: String,
    pub encrypted_key: bool,
    pub tcp: bool,
    pub openvpn_auth: OpenVpnAuth,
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
            all_users: false,
            server: String::new(),
            port: String::new(),
            username: String::new(),
            ca: String::new(),
            cert: String::new(),
            key: String::new(),
            encrypted_key: false,
            tcp: false,
            openvpn_auth: OpenVpnAuth::Password,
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
    pub all_users: bool,
    pub config: Config,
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
        encrypted_key: bool,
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

fn fnv(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

pub fn interface_name(name: &str) -> String {
    let slug: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(IFACE_SLUG)
        .collect();
    let id = format!("{slug}-{:05x}", fnv(name) & 0xf_ffff);
    id.chars().take(IFACE_MAX).collect()
}

impl Draft {
    pub fn build(self) -> Result<Spec, VpnError> {
        self.kind.require_plugin()?;
        let name = self.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(VpnError::NoName);
        }
        let username = self.username.trim().to_string();
        let config = match self.kind {
            Kind::WireGuard => {
                let private_key = wg_key(self.private_key.expose(), "the private key")?;
                let endpoint = match (host(&self.server)?, port(&self.port)?) {
                    (h, Some(p)) => format!("{h}:{p}"),
                    (_, None) => return Err(VpnError::Missing("the server port")),
                };
                let addresses: Vec<Cidr> = list(&self.addresses, |t| BadCidr(t.into()))?;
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
                let allowed_ips: Vec<Cidr> = list(&self.allowed_ips, |t| BadCidr(t.into()))?;
                if allowed_ips.is_empty() {
                    return Err(VpnError::Missing("the networks to send through the tunnel"));
                }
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
                    allowed_ips,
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
                    ca: if needs_cert {
                        Some(file(&self.ca, "the CA certificate")?)
                    } else {
                        optional_file(&self.ca, "the CA certificate")?
                    },
                    cert: needs_cert
                        .then(|| file(&self.cert, "the client certificate"))
                        .transpose()?,
                    key: needs_cert
                        .then(|| file(&self.key, "the private key"))
                        .transpose()?,
                    encrypted_key: needs_cert && self.encrypted_key,
                }
            }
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
                    cert: (!eap)
                        .then(|| file(&self.cert, "the client certificate"))
                        .transpose()?,
                    key: (!eap)
                        .then(|| file(&self.key, "the private key"))
                        .transpose()?,
                }
            }
        };
        Ok(Spec {
            name,
            all_users: self.all_users,
            config,
        })
    }
}

type Data = HashMap<String, String>;

fn path_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn vpn_section(service: &str, data: Data) -> Section {
    Section::from([
        ("service-type", Value::from(service.to_string())),
        ("data", Value::from(data)),
        ("secrets", Value::from(Data::new())),
    ])
}

fn ip_section(addresses: &[Cidr], dns: &[IpAddr], v6: bool, routes_default: bool) -> Section {
    let mine: Vec<&Cidr> = addresses
        .iter()
        .filter(|a| a.addr.is_ipv6() == v6)
        .collect();
    if mine.is_empty() {
        let method = if routes_default {
            "link-local"
        } else {
            "disabled"
        };
        return Section::from([("method", Value::from(method.to_string()))]);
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
        if routes_default {
            s.insert("dns-priority", Value::from(DNS_PRIORITY));
            s.insert("dns-search", Value::from(vec!["~.".to_string()]));
        }
    }
    s
}

impl Spec {
    pub fn settings(&self, user: &str) -> Settings {
        let mut out = Settings::new();
        let mut head = Section::from([
            ("id", Value::from(self.name.clone())),
            ("autoconnect", Value::from(false)),
        ]);
        if !self.all_users {
            head.insert("permissions", Value::from(vec![format!("user:{user}:")]));
        }
        match &self.config {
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
                head.insert("type", Value::from("wireguard"));
                head.insert("interface-name", Value::from(interface_name(&self.name)));
                let default4 = allowed_ips
                    .iter()
                    .any(|c| c.is_default_route() && c.addr.is_ipv4());
                let default6 = allowed_ips
                    .iter()
                    .any(|c| c.is_default_route() && c.addr.is_ipv6());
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
                out.insert("ipv4", ip_section(addresses, dns, false, default4));
                out.insert("ipv6", ip_section(addresses, dns, true, default6));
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
                encrypted_key,
            } => {
                head.insert("type", Value::from("vpn"));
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
                if *encrypted_key {
                    d.insert("cert-pass-flags".into(), AGENT_OWNED.into());
                }
                for (k, v) in [("ca", ca), ("cert", cert), ("key", key)] {
                    if let Some(p) = v {
                        d.insert(k.into(), path_text(p));
                    }
                }
                out.insert(
                    "vpn",
                    vpn_section("org.freedesktop.NetworkManager.openvpn", d),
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
                head.insert("type", Value::from("vpn"));
                let method = match auth {
                    IpsecAuth::Eap => "eap",
                    IpsecAuth::Key => "key",
                };
                let mut d = Data::from([
                    ("address".into(), gateway.clone()),
                    ("method".into(), method.into()),
                    ("virtual".into(), "yes".into()),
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
                    vpn_section("org.freedesktop.NetworkManager.strongswan", d),
                );
            }
        }
        out.insert("connection", head);
        out
    }
}

pub async fn add(conn: &Connection, spec: &Spec) -> Result<(), String> {
    let user = current_user();
    add_connection(conn, spec.settings(&user), spec.all_users)
        .await
        .map_err(|e| format!("adding the VPN {}: {e}", spec.name))
}
