use crate::ui::Switch;
use anyhow::{Result, anyhow};
use clap::{Args, Subcommand};
use rot_core::cli::emit;
use rot_core::dns;
use rot_core::{fmt, usage};
use rot_desktop::abus::block_on_bus;
use rot_desktop::nm::{self, NetState, Security, VpnState};
use rot_desktop::nm_conn;
use rot_desktop::nm_eap::{Draft, Kind, Phase2, Validation};
use rot_desktop::nm_vpn;
use rot_desktop::store::{Layers, Scope, Target};
use rot_sys::secret::Secret;
use serde::Serialize;

#[derive(Subcommand)]
pub enum NetworkCmd {
    #[command(
        about = "Show network devices and connections",
        long_about = "Show every network device with its state, address and connection, and whether Wi-Fi is on. Needs NetworkManager."
    )]
    Status,

    #[command(
        about = "List Wi-Fi networks, switch Wi-Fi, disconnect or forget",
        long_about = "Without a subcommand, list the Wi-Fi networks the adapter sees with signal strength and security; the connected one comes first. `on` and `off` switch the radio, `disconnect` leaves the current network and `forget` deletes a saved one."
    )]
    Wifi {
        #[command(subcommand)]
        cmd: Option<WifiCmd>,
    },

    #[command(
        about = "List or change a saved connection's settings",
        long_about = "Without a subcommand, list saved Wi-Fi and wired connections. `set` changes automatic connection, data use (metered), IPv4 address, DNS, hardware address, MTU and proxy auto-config. Changes apply the next time the connection starts."
    )]
    Connection {
        #[command(subcommand)]
        cmd: Option<ConnectionCmd>,
    },

    #[command(
        about = "Share this connection over Wi-Fi",
        long_about = "Start a Wi-Fi access point that shares the internet connection. The password (12 to 63 characters) is asked for with no echo, or read from --password-fd; leave it empty to have a strong one made and shown once. The hotspot uses your Wi-Fi adapter, so it refuses to start when Wi-Fi is your only uplink unless you pass --yes.",
        after_help = "Examples:\n  rot network hotspot MyHotspot"
    )]
    Hotspot {
        #[arg(help = "Network name other devices will see")]
        ssid: String,

        #[arg(
            long,
            value_name = "FD",
            help = "Read the password from this file descriptor"
        )]
        password_fd: Option<u32>,

        #[arg(
            long,
            help = "Start even if this takes Wi-Fi away from this computer's only uplink"
        )]
        yes: bool,
    },

    #[command(
        about = "Wired connections",
        long_about = "Set up wired connections that need more than a cable, such as 802.1X."
    )]
    Wired {
        #[command(subcommand)]
        cmd: WiredCmd,
    },

    #[command(
        about = "Show or change airplane mode",
        long_about = "Without an argument, show whether airplane mode (all radios off) is on. With on or off, switch it."
    )]
    Airplane {
        #[arg(value_enum, help = "on or off; omit to show the current state")]
        state: Option<Switch>,
    },

    #[command(
        name = "dns-over-tls",
        about = "Show or change encrypted DNS lookups",
        long_about = "Without an argument, show the DNS over TLS mode. With one, save it as network.dns_over_tls and apply it at once through rot-helper, which writes a systemd-resolved drop-in and restarts systemd-resolved (administrator authorization). off sends lookups in the clear, opportunistic (the default) encrypts when the server can, strict refuses servers that cannot.",
        after_help = "Examples:\n  rot network dns-over-tls\n  rot network dns-over-tls strict"
    )]
    DnsOverTls {
        #[arg(value_parser = ["off", "opportunistic", "strict"], help = "off, opportunistic or strict; omit to show the current mode")]
        mode: Option<String>,
    },

    #[command(
        about = "List, connect and disconnect VPNs",
        long_about = "Manage the VPN and WireGuard connections NetworkManager knows. Without a subcommand they are listed."
    )]
    Vpn {
        #[command(subcommand)]
        cmd: Option<VpnCmd>,
    },
}

#[derive(Args)]
pub struct EapArgs {
    #[arg(long, help = "Authentication: peap, ttls or tls")]
    eap: Option<Kind>,

    #[arg(long, help = "Inner authentication: mschapv2, pap or gtc")]
    phase2: Option<Phase2>,

    #[arg(long, help = "User name (identity) for the network")]
    identity: Option<String>,

    #[arg(long, help = "Anonymous outer identity, if the network wants one")]
    anonymous_identity: Option<String>,

    #[arg(
        long,
        group = "validation",
        help = "Validate the server with this CA certificate file"
    )]
    ca_cert: Option<std::path::PathBuf>,

    #[arg(
        long,
        group = "validation",
        requires = "domain",
        help = "Validate the server with the system certificates (needs --domain)"
    )]
    system_ca: bool,

    #[arg(
        long,
        group = "validation",
        help = "Do not validate the server. Insecure: anyone nearby can pose as the network"
    )]
    no_validate: bool,

    #[arg(
        long,
        help = "Server name its certificate must carry, such as radius.example.edu"
    )]
    domain: Option<String>,

    #[arg(long, help = "Client certificate file (TLS)")]
    cert_file: Option<std::path::PathBuf>,

    #[arg(long, help = "Private key file (TLS)")]
    key_file: Option<std::path::PathBuf>,

    #[arg(
        long,
        help = "Make the connection available to all users (asks for administrator approval); the default is your account only"
    )]
    all_users: bool,

    #[arg(long, help = "The private key is encrypted: ask for its password")]
    encrypted_key: bool,

    #[arg(
        long,
        value_name = "FD",
        help = "Read the password from this file descriptor instead of asking"
    )]
    password_fd: Option<u32>,

    #[arg(
        long,
        value_name = "FD",
        help = "Read the private key password from this file descriptor"
    )]
    key_password_fd: Option<u32>,
}

impl EapArgs {
    fn draft(&self, what: &str) -> Result<Draft> {
        let Some(kind) = self.eap else {
            usage!("{what} needs --eap peap, ttls or tls");
        };
        let validation = if self.no_validate {
            Validation::Unvalidated
        } else if self.system_ca {
            Validation::System
        } else if self.ca_cert.is_some() {
            Validation::CaFile
        } else {
            usage!(
                "say how to check the server: --ca-cert FILE, --system-ca --domain NAME, or --no-validate"
            );
        };
        let path = |p: &Option<std::path::PathBuf>| {
            p.as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };
        let ask = |label: &str, fd| -> Result<Secret> {
            rot_sys::term::prompt_secret(label, fd).map_err(|e| anyhow!("{e}"))
        };
        let mut draft = Draft::new(kind, validation);
        if let Some(p) = self.phase2 {
            draft.phase2 = p;
        }
        draft.identity = match &self.identity {
            Some(i) => i.clone(),
            None => usage!("{what} needs --identity"),
        };
        draft.anonymous_identity = self.anonymous_identity.clone().unwrap_or_default();
        draft.ca_file = path(&self.ca_cert);
        draft.domain = self.domain.clone().unwrap_or_default();
        draft.client_cert = path(&self.cert_file);
        draft.private_key = path(&self.key_file);
        if kind.uses_password() {
            draft.password = ask("Network password: ", self.password_fd)?;
        } else if self.encrypted_key {
            draft.key_password = ask("Private key password: ", self.key_password_fd)?;
        }
        Ok(draft)
    }
}

#[derive(Subcommand)]
pub enum ConnectionCmd {
    #[command(about = "List the saved connections")]
    List,

    #[command(about = "Change a saved connection")]
    Set {
        #[arg(help = "Connection name from `rot network connection`")]
        name: String,

        #[arg(long, value_enum, help = "Connect automatically: on or off")]
        autoconnect: Option<Switch>,

        #[arg(long, help = "Data use: auto, yes (metered) or no")]
        metered: Option<nm_conn::Metered>,

        #[arg(long, help = "IPv4 method: auto, manual or disabled")]
        ipv4: Option<nm_conn::Method>,

        #[arg(
            long,
            help = "Manual IPv4 address with prefix, such as 192.168.1.20/24"
        )]
        address: Option<String>,

        #[arg(long, help = "Manual IPv4 gateway")]
        gateway: Option<String>,

        #[arg(long, help = "IPv6 method: auto, manual or disabled")]
        ipv6: Option<nm_conn::Method>,

        #[arg(long, help = "Manual IPv6 address with prefix, such as fd00::20/64")]
        address6: Option<String>,

        #[arg(long, help = "Manual IPv6 gateway")]
        gateway6: Option<String>,

        #[arg(long, help = "DNS servers, comma separated; empty for automatic")]
        dns: Option<String>,

        #[arg(long, help = "Hardware address: permanent, random or stable")]
        mac: Option<nm_conn::Mac>,

        #[arg(long, help = "MTU; empty for automatic")]
        mtu: Option<String>,

        #[arg(long, help = "Proxy auto-config address; empty for no proxy")]
        pac: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum WiredCmd {
    #[command(
        name = "802.1x",
        about = "Connect a wired port that needs 802.1X sign-in",
        long_about = "Create and connect a wired 802.1X connection with the same options as `rot network wifi connect --eap`. The password is asked for with no echo, or read from --password-fd; it is never an argument.",
        after_help = "Examples:\n  rot network wired 802.1x office --eap peap --phase2 mschapv2 --identity me@example.com --system-ca --domain radius.example.com"
    )]
    Dot1x {
        #[arg(help = "A name for the connection")]
        name: String,

        #[arg(
            long,
            help = "Network interface, such as enp3s0 (default: the first wired one)"
        )]
        interface: Option<String>,

        #[command(flatten)]
        eap: EapArgs,
    },
}

#[derive(Subcommand)]
pub enum WifiCmd {
    #[command(about = "List the Wi-Fi networks in range")]
    List,

    #[command(
        about = "Join a Wi-Fi network",
        long_about = "Join a network in range, or a hidden one with --hidden. Open, WPA, WPA3 and WPA-Enterprise (802.1X) networks are supported; WEP is not. A saved network connects without any options. New connections belong to your account unless you pass --all-users. Passwords are asked for with no echo, or read from --password-fd; they are never arguments.",
        after_help = "Examples:\n  rot network wifi connect Home\n  rot network wifi connect Cafe --hidden --security wpa\n  rot network wifi connect eduroam --eap peap --phase2 mschapv2 --identity me@uni.edu --system-ca --domain radius.uni.edu"
    )]
    Connect {
        #[arg(help = "Network name")]
        ssid: String,

        #[arg(long, help = "The network does not announce its name")]
        hidden: bool,

        #[arg(
            long,
            value_parser = parse_security,
            help = "Security of a hidden network: open, wpa, wpa3 or enterprise"
        )]
        security: Option<Security>,

        #[command(flatten)]
        eap: EapArgs,
    },

    #[command(about = "Turn the Wi-Fi radio on")]
    On,

    #[command(about = "Turn the Wi-Fi radio off")]
    Off,

    #[command(about = "Leave the Wi-Fi network you are connected to")]
    Disconnect,

    #[command(about = "Delete a saved Wi-Fi network")]
    Forget {
        #[arg(help = "Network name from `rot network wifi`")]
        ssid: String,
    },
}

#[derive(Args)]
pub struct VpnAdd {
    #[arg(help = "wireguard, openvpn or ipsec")]
    kind: nm_vpn::Kind,

    #[arg(help = "A name for the connection")]
    name: String,

    #[arg(long, help = "Server host name or address (WireGuard: the endpoint)")]
    server: String,

    #[arg(long, help = "Server port")]
    port: Option<String>,

    #[arg(
        long,
        help = "WireGuard: tunnel address with prefix, such as 10.0.0.2/24 (comma separated)"
    )]
    address: Option<String>,

    #[arg(long, help = "WireGuard: DNS servers, comma separated")]
    dns: Option<String>,

    #[arg(long, help = "WireGuard: the server's public key")]
    peer_key: Option<String>,

    #[arg(
        long,
        help = "WireGuard: networks sent through the tunnel (default: all)"
    )]
    allowed_ips: Option<String>,

    #[arg(long, help = "WireGuard: MTU")]
    mtu: Option<String>,

    #[arg(long, help = "WireGuard: also ask for a preshared key")]
    preshared: bool,

    #[arg(
        long,
        value_name = "FD",
        help = "WireGuard: read the private key text from this file descriptor"
    )]
    wireguard_key_fd: Option<u32>,

    #[arg(
        long,
        value_name = "FD",
        help = "WireGuard: read the preshared key from this file descriptor"
    )]
    preshared_key_fd: Option<u32>,

    #[arg(long, help = "OpenVPN: use TCP")]
    tcp: bool,

    #[arg(
        long,
        help = "OpenVPN: password, certificate or both; IPsec: eap or key"
    )]
    auth: Option<String>,

    #[arg(long, help = "User name")]
    username: Option<String>,

    #[arg(long, help = "CA certificate file")]
    ca_cert: Option<std::path::PathBuf>,

    #[arg(long, help = "Client certificate file")]
    cert_file: Option<std::path::PathBuf>,

    #[arg(long, help = "Private key file")]
    key_file: Option<std::path::PathBuf>,

    #[arg(long, help = "OpenVPN: the private key file has a password")]
    encrypted_key: bool,

    #[arg(
        long,
        help = "Make the connection available to all users (asks for administrator approval)"
    )]
    all_users: bool,
}

#[derive(Subcommand)]
pub enum VpnCmd {
    #[command(about = "List the VPN connections")]
    List,

    #[command(
        about = "Import an OpenVPN or WireGuard file",
        long_about = "Add a VPN connection from an OpenVPN .ovpn or WireGuard .conf file (full path)."
    )]
    Import {
        #[arg(help = "Full path to the .ovpn or .conf file")]
        file: String,
    },

    #[command(
        about = "Create a VPN connection",
        long_about = "Create a WireGuard, OpenVPN or IPsec/IKEv2 connection. OpenVPN and IPsec need their NetworkManager plugin; if it is missing the error names the optional group to install. Passwords and one-time codes are asked for when you connect (and can be kept in the Secrets vault). A WireGuard private key is asked for with no echo, or read from --private-key-fd; it is never an argument.",
        after_help = "Examples:\n  rot network vpn add wireguard home --server vpn.example.com --port 51820 --address 10.0.0.2/24 --peer-key KEY= --dns 10.0.0.1\n  rot network vpn add openvpn work --server vpn.example.com --auth password --username me --ca-cert /home/me/ca.pem --all-users"
    )]
    Add(Box<VpnAdd>),

    #[command(about = "Delete a VPN connection")]
    Remove {
        #[arg(help = "Connection name from `rot network vpn`")]
        name: String,
    },

    #[command(about = "Connect a VPN")]
    Up {
        #[arg(help = "Connection name from `rot network vpn`")]
        name: String,
    },

    #[command(about = "Disconnect a VPN")]
    Down {
        #[arg(help = "Connection name from `rot network vpn`")]
        name: String,
    },
}

fn parse_security(s: &str) -> Result<Security, String> {
    Security::from_name(s).ok_or_else(|| format!("{s:?} is not open, wpa, wpa3 or enterprise"))
}

impl NetworkCmd {
    pub fn reports(&self) -> bool {
        match self {
            NetworkCmd::Status => true,
            NetworkCmd::Wifi { cmd } => cmd.as_ref().is_none_or(|c| matches!(c, WifiCmd::List)),
            NetworkCmd::Wired { .. } | NetworkCmd::Hotspot { .. } => false,
            NetworkCmd::Connection { cmd } => cmd
                .as_ref()
                .is_none_or(|c| matches!(c, ConnectionCmd::List)),
            NetworkCmd::Airplane { state } => state.is_none(),
            NetworkCmd::DnsOverTls { mode } => mode.is_none(),
            NetworkCmd::Vpn { cmd } => cmd.as_ref().is_none_or(|c| matches!(c, VpnCmd::List)),
        }
    }
}

fn state() -> Result<NetState> {
    block_on_bus(true, async |c| nm::read(c).await.map_err(|e| e.to_string())).map_err(|e| {
        anyhow!("{e}; NetworkManager must be running (`systemctl start NetworkManager`)")
    })
}

#[derive(Serialize)]
struct Device {
    interface: String,
    kind: &'static str,
    state: &'static str,
    address: Option<String>,
    connection: Option<String>,
}

#[derive(Serialize)]
struct Status {
    wifi: bool,
    airplane: bool,
    devices: Vec<Device>,
}

#[derive(Serialize)]
struct Network {
    ssid: String,
    signal: u8,
    security: &'static str,
    connected: bool,
    saved: bool,
}

#[derive(Serialize)]
struct SavedRow {
    name: String,
    kind: &'static str,
    autoconnect: bool,
    metered: &'static str,
    ipv4: String,
    dns: Vec<String>,
}

#[derive(Serialize)]
struct Vpn {
    name: String,
    kind: &'static str,
    state: &'static str,
}

fn vpns(s: &NetState) -> Vec<Vpn> {
    s.vpns
        .iter()
        .map(|v| Vpn {
            name: v.name.clone(),
            kind: v.kind(),
            state: match v.state {
                VpnState::On => "connected",
                VpnState::Connecting => "connecting",
                VpnState::Off => "off",
            },
        })
        .collect()
}

fn vpn_uuid(s: &NetState, name: &str) -> Result<String> {
    match s.vpns.iter().find(|v| v.name == name) {
        Some(v) => Ok(v.uuid.clone()),
        None => {
            let names: Vec<&str> = s.vpns.iter().map(|v| v.name.as_str()).collect();
            usage!("no VPN named {name:?}; known: {}", names.join(", "))
        }
    }
}

fn dns_over_tls(json: bool, mode: Option<String>) -> Result<()> {
    let env = crate::store::env()?;
    let key = "network.dns_over_tls";
    match mode {
        None => {
            let layers = Layers::load(&env, Target::ROT).map_err(|e| anyhow!(e))?;
            let current = layers
                .effective(key)
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_else(|| dns::Mode::default().name().to_string());
            emit(json, &current, |m| println!("{m}"))
        }
        Some(m) => {
            let saved =
                crate::store::write(&env, Scope::User, Target::ROT, key, &toml::Value::String(m))?;
            crate::store::report(&env, Scope::User, Target::ROT, key, &saved);
            Ok(())
        }
    }
}

fn vpn_add(a: VpnAdd) -> Result<()> {
    let ask = |label: &str, fd| rot_sys::term::prompt_secret(label, fd).map_err(|e| anyhow!("{e}"));
    let mut d = nm_vpn::Draft::new(a.kind);
    d.name = a.name;
    d.server = a.server;
    d.port = a.port.unwrap_or_default();
    d.addresses = a.address.unwrap_or_default();
    d.dns = a.dns.unwrap_or_default();
    d.peer_key = a.peer_key.unwrap_or_default();
    if let Some(ips) = a.allowed_ips {
        d.allowed_ips = ips;
    }
    d.mtu = a.mtu.unwrap_or_default();
    d.tcp = a.tcp;
    if let Some(auth) = &a.auth {
        match a.kind {
            nm_vpn::Kind::OpenVpn => d.openvpn_auth = auth.parse().map_err(|e| anyhow!("{e}"))?,
            nm_vpn::Kind::Ipsec => d.ipsec_auth = auth.parse().map_err(|e| anyhow!("{e}"))?,
            _ => usage!("--auth applies to OpenVPN and IPsec only"),
        }
    }
    d.username = a.username.unwrap_or_default();
    let path = |p: &Option<std::path::PathBuf>| {
        p.as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    };
    d.ca = path(&a.ca_cert);
    d.cert = path(&a.cert_file);
    d.key = path(&a.key_file);
    d.encrypted_key = a.encrypted_key;
    d.all_users = a.all_users;
    if a.kind == nm_vpn::Kind::WireGuard {
        d.private_key = ask("WireGuard private key: ", a.wireguard_key_fd)?;
        if a.preshared {
            d.preshared_key = ask("Preshared key: ", a.preshared_key_fd)?;
        }
    }
    let spec = d.build().map_err(|e| anyhow!("{e}"))?;
    done_bus(block_on_bus(true, async |c| nm_vpn::add(c, &spec).await))
}

fn done_bus(r: Result<(), String>) -> Result<()> {
    r.map_err(|e| anyhow!(e))
}

const ACTIVATION_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn wifi_connect(
    s: &NetState,
    ssid: &str,
    hidden: bool,
    security: Option<Security>,
    eap: &EapArgs,
) -> Result<()> {
    let seen = s.aps.iter().find(|a| a.ssid == ssid);
    let (device, ap, security) = match (seen, hidden) {
        (Some(a), false) => (a.device.clone(), a.path.clone(), a.security),
        (_, true) => {
            let Some(d) = s.devices.iter().find(|d| d.kind == nm::DevKind::Wifi) else {
                usage!("this computer has no Wi-Fi adapter");
            };
            let Some(sec) = security else {
                usage!("a hidden network needs --security open, wpa, wpa3 or enterprise");
            };
            (d.path.clone(), "/".to_string(), sec)
        }
        (None, false) => usage!(
            "{ssid:?} is not in range; run `rot network wifi` to see networks, or add --hidden"
        ),
    };
    let known = s.aps.iter().any(|a| a.ssid == ssid && a.known)
        || s.saved.iter().any(|c| c.wifi && c.name == ssid);
    let secret;
    let eap_built;
    let credential = if known {
        nm::Credential::None
    } else if security.needs_eap() {
        eap_built = eap
            .draft("a WPA-Enterprise network")?
            .build()
            .map_err(|e| anyhow!("{e}"))?;
        nm::Credential::Eap(&eap_built)
    } else if security.needs_password() {
        secret = rot_sys::term::prompt_secret("Network password: ", eap.password_fd)
            .map_err(|e| anyhow!("{e}"))?;
        nm::Credential::Password(&secret)
    } else {
        nm::Credential::None
    };
    let join = nm::Join {
        device: &device,
        ap: Some(&ap),
        ssid,
        security,
        hidden,
        all_users: eap.all_users,
        credential,
    };
    block_on_bus(true, async |c| {
        nm::wifi_join(c, &join).await?;
        nm::wait_activation(c, &device, ACTIVATION_WAIT).await
    })
    .map_err(|e| anyhow!(e))
}

pub fn run(json: bool, cmd: NetworkCmd) -> Result<()> {
    if let NetworkCmd::DnsOverTls { mode } = cmd {
        return dns_over_tls(json, mode);
    }
    let s = state()?;
    let done = |r: Result<(), String>| r.map_err(|e| anyhow!(e));
    match cmd {
        NetworkCmd::Status => {
            let out = Status {
                wifi: s.wifi_enabled,
                airplane: s.airplane(),
                devices: s
                    .devices
                    .iter()
                    .map(|d| Device {
                        interface: d.iface.clone(),
                        kind: d.kind.label(),
                        state: d.state.label(),
                        address: d.ip4.clone(),
                        connection: d.connection.clone(),
                    })
                    .collect(),
            };
            emit(json, &out, |o| {
                println!(
                    "Wi-Fi is {}{}.",
                    if o.wifi { "on" } else { "off" },
                    if o.airplane { " (airplane mode)" } else { "" }
                );
                let mut t = fmt::Table::new(&["Device", "Kind", "State", "Address", "Connection"]);
                for d in &o.devices {
                    t.row([
                        d.interface.clone(),
                        d.kind.to_string(),
                        d.state.to_string(),
                        d.address.clone().unwrap_or_default(),
                        d.connection.clone().unwrap_or_default(),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        NetworkCmd::DnsOverTls { .. } => Ok(()),
        NetworkCmd::Airplane { state: None } => emit(json, &s.airplane(), |on| {
            println!("{}", if *on { "on" } else { "off" })
        }),
        NetworkCmd::Airplane { state: Some(state) } => done(block_on_bus(true, async |c| {
            nm::set_airplane(c, state.on()).await
        })),
        NetworkCmd::Connection {
            cmd: None | Some(ConnectionCmd::List),
        } => {
            let rows: Vec<SavedRow> = s
                .saved
                .iter()
                .map(|c| SavedRow {
                    name: c.name.clone(),
                    kind: if c.wifi { "Wi-Fi" } else { "Wired" },
                    autoconnect: c.props.autoconnect,
                    metered: c.props.metered.name(),
                    ipv4: match &c.props.ipv4 {
                        nm_conn::Ip::Auto => "auto".to_string(),
                        nm_conn::Ip::Disabled => "disabled".to_string(),
                        nm_conn::Ip::Manual { address, .. } => address.text(),
                    },
                    dns: c.props.dns.iter().map(ToString::to_string).collect(),
                })
                .collect();
            emit(json, &rows, |rows| {
                let mut t = fmt::Table::new(&["Name", "Kind", "Auto", "Data use", "IPv4", "DNS"]);
                for r in rows {
                    t.row([
                        r.name.clone(),
                        r.kind.to_string(),
                        if r.autoconnect { "yes" } else { "no" }.to_string(),
                        r.metered.to_string(),
                        r.ipv4.clone(),
                        r.dns.join(", "),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        NetworkCmd::Connection {
            cmd:
                Some(ConnectionCmd::Set {
                    name,
                    autoconnect,
                    metered,
                    ipv4,
                    address,
                    gateway,
                    ipv6,
                    address6,
                    gateway6,
                    dns,
                    mac,
                    mtu,
                    pac,
                }),
        } => {
            let Some(saved) = s.saved.iter().find(|c| c.name == name) else {
                let names: Vec<&str> = s.saved.iter().map(|c| c.name.as_str()).collect();
                usage!(
                    "no saved connection named {name:?}; known: {}",
                    names.join(", ")
                );
            };
            let mut d = nm_conn::Draft::of(&saved.props);
            if let Some(a) = autoconnect {
                d.autoconnect = a.on();
            }
            d.metered = metered.unwrap_or(d.metered);
            d.ipv4.method = ipv4.unwrap_or(d.ipv4.method);
            d.ipv6.method = ipv6.unwrap_or(d.ipv6.method);
            d.mac = mac.unwrap_or(d.mac);
            d.ipv4.address = address.unwrap_or(d.ipv4.address);
            d.ipv4.gateway = gateway.unwrap_or(d.ipv4.gateway);
            d.ipv6.address = address6.unwrap_or(d.ipv6.address);
            d.ipv6.gateway = gateway6.unwrap_or(d.ipv6.gateway);
            d.dns = dns.unwrap_or(d.dns);
            d.mtu = mtu.unwrap_or(d.mtu);
            d.pac = pac.unwrap_or(d.pac);
            let props = d.build().map_err(|e| anyhow!("{e}"))?;
            let uuid = saved.uuid.clone();
            block_on_bus(true, async |c| {
                nm_conn::apply(c, &uuid, &props)
                    .await
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| anyhow!(e))
        }
        NetworkCmd::Hotspot {
            ssid,
            password_fd,
            yes,
        } => {
            let Some(dev) = s.devices.iter().find(|d| d.kind == nm::DevKind::Wifi) else {
                usage!("this computer has no Wi-Fi adapter");
            };
            if nm_conn::drops_uplink(&s) && !yes {
                usage!(
                    "Wi-Fi is this computer's only connection and the hotspot would take it offline; add --yes to go on"
                );
            }
            let device = dev.path.clone();
            let typed = rot_sys::term::prompt_secret(
                "Hotspot password (empty for a generated one): ",
                password_fd,
            )
            .map_err(|e| anyhow!("{e}"))?;
            let (password, generated) = if typed.is_empty() {
                let made = nm_conn::generate_password()
                    .ok_or_else(|| anyhow!("the system could not make a random password"))?;
                (made, true)
            } else {
                (typed, false)
            };
            block_on_bus(true, async |c| {
                nm_conn::hotspot(c, &device, &ssid, &password)
                    .await
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| anyhow!(e))?;
            if generated {
                println!("Hotspot password: {}", password.expose());
            }
            Ok(())
        }
        NetworkCmd::Wired {
            cmd:
                WiredCmd::Dot1x {
                    name,
                    interface,
                    eap,
                },
        } => {
            let Some(dev) = s.devices.iter().find(|d| {
                d.kind == nm::DevKind::Ethernet && interface.as_ref().is_none_or(|i| &d.iface == i)
            }) else {
                usage!("no wired interface found; see `rot network status`");
            };
            let device = dev.path.clone();
            let built = eap.draft("802.1X")?.build().map_err(|e| anyhow!("{e}"))?;
            done(block_on_bus(true, async |c| {
                nm::wired_connect_8021x(c, &device, &name, &built, eap.all_users).await?;
                nm::wait_activation(c, &device, ACTIVATION_WAIT).await
            }))
        }
        NetworkCmd::Wifi {
            cmd:
                Some(WifiCmd::Connect {
                    ssid,
                    hidden,
                    security,
                    eap,
                }),
        } => wifi_connect(&s, &ssid, hidden, security, &eap),
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::On),
        } => done(block_on_bus(true, async |c| nm::set_wifi(c, true).await)),
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::Off),
        } => done(block_on_bus(true, async |c| nm::set_wifi(c, false).await)),
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::Disconnect),
        } => {
            let Some(dev) = s
                .devices
                .iter()
                .find(|d| d.kind == nm::DevKind::Wifi && d.connection.is_some())
            else {
                usage!("Wi-Fi is not connected to a network");
            };
            let path = dev.path.clone();
            done(block_on_bus(true, async |c| {
                nm::wifi_disconnect(c, &path).await
            }))
        }
        NetworkCmd::Wifi {
            cmd: Some(WifiCmd::Forget { ssid }),
        } => done(block_on_bus(true, async |c| {
            nm::wifi_forget(c, &ssid).await
        })),
        NetworkCmd::Wifi { .. } => {
            let rows: Vec<Network> = s
                .aps
                .iter()
                .map(|a| Network {
                    ssid: a.ssid.clone(),
                    signal: a.strength,
                    security: a.security.label(),
                    connected: a.active,
                    saved: a.known,
                })
                .collect();
            emit(json, &rows, |rows| {
                let mut t = fmt::Table::new(&["", "Network", "Signal", "Security", "Saved"]);
                for r in rows {
                    t.row([
                        if r.connected { "*" } else { "" }.to_string(),
                        r.ssid.clone(),
                        format!("{}%", r.signal),
                        r.security.to_string(),
                        if r.saved { "yes" } else { "" }.to_string(),
                    ]);
                }
                crate::ui::print_table(&t);
            })
        }
        NetworkCmd::Vpn {
            cmd: None | Some(VpnCmd::List),
        } => emit(json, &vpns(&s), |rows| {
            let mut t = fmt::Table::new(&["Name", "Kind", "State"]);
            for r in rows {
                t.row([r.name.clone(), r.kind.to_string(), r.state.to_string()]);
            }
            crate::ui::print_table(&t);
        }),
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Import { file }),
        } => done(nm::vpn_import(&file)),
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Add(add)),
        } => vpn_add(*add),
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Remove { name }),
        } => {
            let uuid = vpn_uuid(&s, &name)?;
            done(block_on_bus(true, async |c| nm::vpn_delete(c, &uuid).await))
        }
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Up { name }),
        } => {
            let uuid = vpn_uuid(&s, &name)?;
            block_on_bus(true, async |c| nm::vpn_connect(c, &uuid).await).map_err(|e| anyhow!(e))
        }
        NetworkCmd::Vpn {
            cmd: Some(VpnCmd::Down { name }),
        } => {
            let uuid = vpn_uuid(&s, &name)?;
            block_on_bus(true, async |c| nm::vpn_disconnect(c, &uuid).await).map_err(|e| anyhow!(e))
        }
    }
}
