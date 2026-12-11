use rot_core::schema::{PathKind, Ty};
use rot_desktop::nm::Security;
use rot_desktop::nm_conn as conn;
use rot_desktop::nm_eap::{Draft, Eap, Kind, Phase2, Validation};
use rot_desktop::nm_vpn as vpn;
use rot_sys::secret::Secret;
use rot_ui::{DialogBody, DialogResult, DialogSpec};

use crate::dialogs;
use crate::live::Op;

const KIND: &str = "kind";
const VALIDATION: &str = "validation";
const PHASE2: &str = "phase2";
const IDENTITY: &str = "identity";
const ANONYMOUS: &str = "anonymous";
const CA: &str = "ca";
const DOMAIN: &str = "domain";
const CERT: &str = "cert";
const KEY: &str = "key";
const KEY_PASSWORD: &str = "key-password";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Choose,
    Details,
}

fn choice<T: Copy>(
    all: &[T],
    name: impl Fn(T) -> &'static str,
    label: impl Fn(T) -> &'static str,
) -> Ty {
    Ty::Choice(
        all.iter()
            .map(|v| (name(*v).to_string(), label(*v).to_string()))
            .collect(),
    )
}

fn certificate(extensions: &[&str]) -> Ty {
    Ty::Path {
        kind: PathKind::File,
        extensions: extensions.iter().map(|e| (*e).to_string()).collect(),
        unset: None,
    }
}

const CERT_FILES: &[&str] = &["pem", "crt", "cer", "der"];
pub const ALL_USERS: &str = "Available to all users (asks for administrator approval)";
const KEY_FILES: &[&str] = &["pem", "key", "der"];

fn body(network: &str, stage: Stage, draft: &Draft, error: Option<&str>) -> DialogBody {
    let mut text = match stage {
        Stage::Choose => format!(
            "{network} uses WPA-Enterprise (802.1X). Choose how it signs you in and how its server is checked."
        ),
        Stage::Details => format!("Sign in to {network}."),
    };
    if stage == Stage::Details && draft.validation == Validation::Unvalidated {
        text.push_str(
            "\n\nWarning: the server will not be validated. Anyone nearby can pose as this network and capture your password. Use this only when you cannot get the CA certificate.",
        );
    }
    if let Some(e) = error {
        text = format!("{e}\n\n{text}");
    }
    DialogBody::Text(text)
}

pub enum Target {
    Wifi {
        device: String,
        ap: String,
        ssid: String,
        hidden: bool,
    },
    Wired {
        device: String,
        name: String,
    },
}

impl Target {
    fn label(&self) -> &str {
        match self {
            Target::Wifi { ssid, .. } => ssid,
            Target::Wired { name, .. } => name,
        }
    }
}

pub struct Flow {
    all_users: bool,
    target: Target,
    stage: Stage,
    draft: Draft,
    error: Option<String>,
}

pub enum Next {
    Ask(Box<Flow>),
    Run(Box<Op>),
}

impl Flow {
    pub fn start(target: Target) -> Box<Flow> {
        Box::new(Flow {
            all_users: false,
            target,
            stage: Stage::Choose,
            draft: Draft::new(Kind::Peap, Validation::System),
            error: None,
        })
    }

    pub fn spec(&self) -> DialogSpec {
        spec(
            self.target.label(),
            self.stage,
            &self.draft,
            self.error.as_deref(),
            self.all_users,
        )
    }

    pub fn answer(mut self: Box<Flow>, mut r: DialogResult) -> Next {
        self.error = None;
        match self.stage {
            Stage::Choose => {
                read_choice(&r, &mut self.draft);
                self.stage = Stage::Details;
            }
            Stage::Details => {
                read_details(&mut r, &mut self.draft);
                self.all_users = r.bool("all-users").unwrap_or(false);
                match self.draft.clone().build() {
                    Ok(eap) => return Next::Run(Box::new(self.op(eap))),
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
        Next::Ask(self)
    }

    fn op(&self, eap: Eap) -> Op {
        let eap = Box::new(eap);
        match &self.target {
            Target::Wifi {
                device,
                ap,
                ssid,
                hidden,
            } => Op::WifiEnterprise {
                device: device.clone(),
                ap: ap.clone(),
                ssid: ssid.clone(),
                hidden: *hidden,
                all_users: self.all_users,
                eap,
            },
            Target::Wired { device, name } => Op::WiredEnterprise {
                device: device.clone(),
                name: name.clone(),
                all_users: self.all_users,
                eap,
            },
        }
    }
}

pub fn hidden_spec() -> DialogSpec {
    let kinds = Security::JOINABLE_HIDDEN
        .iter()
        .map(|s| (s.name().to_string(), s.label().to_string()))
        .collect();
    let spec = DialogSpec::new(
        "Join a hidden network",
        DialogBody::Text(
            "A hidden network does not announce its name. Enter it exactly and say how it is secured.".into(),
        ),
    )
    .text_field("ssid", "Network name", "")
    .pick_field("security", "Security", Ty::Choice(kinds), Security::WpaPsk.name());
    dialogs::with_buttons(spec, "Next")
}

pub fn hidden_op(device: String, ssid: &str, security: &str) -> Result<Op, String> {
    if ssid.is_empty() || ssid.len() > 32 {
        return Err("A network name is 1 to 32 bytes long.".into());
    }
    let security = Security::from_name(security).ok_or("Choose how the network is secured.")?;
    Ok(Op::WifiConnect {
        device,
        ap: "/".into(),
        ssid: ssid.to_string(),
        security,
        hidden: true,
        all_users: false,
    })
}

pub fn spec(
    network: &str,
    stage: Stage,
    draft: &Draft,
    error: Option<&str>,
    all_users: bool,
) -> DialogSpec {
    let title = match stage {
        Stage::Choose => "Network security",
        Stage::Details => "Sign in",
    };
    let mut s = DialogSpec::new(title, body(network, stage, draft, error));
    s = match stage {
        Stage::Choose => s
            .pick_field(
                KIND,
                "Authentication",
                choice(Kind::ALL, Kind::name, Kind::label),
                draft.kind.name(),
            )
            .pick_field(
                VALIDATION,
                "Server certificate",
                choice(Validation::ALL, Validation::name, Validation::label),
                draft.validation.name(),
            ),
        Stage::Details => details(s, draft).check_field("all-users", ALL_USERS, all_users),
    };
    dialogs::with_buttons(
        s,
        match stage {
            Stage::Choose => "Next",
            Stage::Details => "Connect",
        },
    )
}

fn details(mut s: DialogSpec, draft: &Draft) -> DialogSpec {
    s = s.text_field(IDENTITY, "User name (identity)", draft.identity.clone());
    if draft.kind.uses_password() {
        s = s
            .text_field(
                ANONYMOUS,
                "Anonymous identity (optional)",
                draft.anonymous_identity.clone(),
            )
            .pick_field(
                PHASE2,
                "Inner authentication",
                choice(draft.kind.phase2(), Phase2::name, Phase2::label),
                draft.phase2.name(),
            )
            .password_field(dialogs::PASSWORD, "Password");
    } else {
        s = s
            .pick_field(
                CERT,
                "Client certificate",
                certificate(CERT_FILES),
                draft.client_cert.clone(),
            )
            .pick_field(
                KEY,
                "Private key",
                certificate(KEY_FILES),
                draft.private_key.clone(),
            )
            .password_field(KEY_PASSWORD, "Private key password (if it has one)");
    }
    match draft.validation {
        Validation::System => s.text_field(
            DOMAIN,
            "Server name the certificate must carry",
            draft.domain.clone(),
        ),
        Validation::CaFile => s
            .pick_field(
                CA,
                "CA certificate",
                certificate(CERT_FILES),
                draft.ca_file.clone(),
            )
            .text_field(DOMAIN, "Server name (optional)", draft.domain.clone()),
        Validation::Unvalidated => s,
    }
}

pub fn read_choice(r: &DialogResult, draft: &mut Draft) {
    if let Some(kind) = r.text(KIND).and_then(|t| t.parse::<Kind>().ok()) {
        draft.kind = kind;
        if !kind.phase2().contains(&draft.phase2) {
            draft.phase2 = kind.phase2().first().copied().unwrap_or(draft.phase2);
        }
    }
    if let Some(v) = r
        .text(VALIDATION)
        .and_then(|t| t.parse::<Validation>().ok())
    {
        draft.validation = v;
    }
}

pub fn read_details(r: &mut DialogResult, draft: &mut Draft) {
    let text = |r: &DialogResult, key: &str| r.text(key).unwrap_or_default().trim().to_string();
    draft.identity = text(r, IDENTITY);
    draft.anonymous_identity = text(r, ANONYMOUS);
    draft.ca_file = text(r, CA);
    draft.domain = text(r, DOMAIN);
    draft.client_cert = text(r, CERT);
    draft.private_key = text(r, KEY);
    if let Some(p) = r.text(PHASE2).and_then(|t| t.parse::<Phase2>().ok()) {
        draft.phase2 = p;
    }
    draft.password = r
        .take_text(dialogs::PASSWORD)
        .map_or_else(Secret::default, Secret::new);
    draft.key_password = r
        .take_text(KEY_PASSWORD)
        .map_or_else(Secret::default, Secret::new);
}

pub enum VpnNext {
    Ask(Box<VpnFlow>),
    Run(Box<Op>),
}

pub struct VpnFlow {
    draft: vpn::Draft,
    chosen: bool,
    error: Option<String>,
}

impl VpnFlow {
    pub fn start() -> Box<VpnFlow> {
        Box::new(VpnFlow {
            draft: vpn::Draft::new(vpn::Kind::WireGuard),
            chosen: false,
            error: None,
        })
    }

    pub fn spec(&self) -> DialogSpec {
        let d = &self.draft;
        let note = |text: &str| match &self.error {
            Some(e) => format!("{e}\n\n{text}"),
            None => text.to_string(),
        };
        if !self.chosen {
            let s = DialogSpec::new(
                "Add a VPN",
                DialogBody::Text(note(
                    "Choose the kind of VPN your provider or employer uses.",
                )),
            )
            .pick_field(
                "vpn-kind",
                "Type",
                choice(vpn::Kind::ALL, vpn::Kind::name, vpn::Kind::label),
                d.kind.name(),
            );
            return dialogs::with_buttons(s, "Next");
        }
        let mut s = DialogSpec::new(
            d.kind.label(),
            DialogBody::Text(note(
                "Passwords and one-time codes are asked for when you connect, and can be kept in the Secrets vault.",
            )),
        )
        .text_field("name", "Connection name", d.name.clone())
        .text_field("server", "Server", d.server.clone());
        s = match d.kind {
            vpn::Kind::WireGuard => s
                .text_field("port", "Server port", d.port.clone())
                .text_field(
                    "addresses",
                    "Tunnel address (such as 10.0.0.2/24)",
                    d.addresses.clone(),
                )
                .text_field("dns", "DNS servers (optional)", d.dns.clone())
                .password_field("private-key", "Your private key")
                .text_field("peer-key", "Server public key", d.peer_key.clone())
                .password_field("preshared-key", "Preshared key (optional)")
                .text_field(
                    "allowed-ips",
                    "Send through the tunnel",
                    d.allowed_ips.clone(),
                )
                .text_field("mtu", "MTU (optional)", d.mtu.clone()),
            vpn::Kind::OpenVpn => s
                .text_field("port", "Port (optional)", d.port.clone())
                .check_field("tcp", "Use TCP instead of UDP", d.tcp)
                .pick_field(
                    "auth",
                    "Authentication",
                    choice(
                        vpn::OpenVpnAuth::ALL,
                        vpn::OpenVpnAuth::name,
                        vpn::OpenVpnAuth::label,
                    ),
                    d.openvpn_auth.name(),
                )
                .text_field("username", "User name", d.username.clone())
                .pick_field(
                    "ca",
                    "CA certificate (needed for certificate login)",
                    certificate(CERT_FILES),
                    d.ca.clone(),
                )
                .pick_field(
                    "cert",
                    "Client certificate",
                    certificate(CERT_FILES),
                    d.cert.clone(),
                )
                .pick_field("key", "Private key", certificate(KEY_FILES), d.key.clone())
                .check_field(
                    "encrypted-key",
                    "The private key has a password",
                    d.encrypted_key,
                ),
            vpn::Kind::Ipsec => s
                .pick_field(
                    "auth",
                    "Authentication",
                    choice(
                        vpn::IpsecAuth::ALL,
                        vpn::IpsecAuth::name,
                        vpn::IpsecAuth::label,
                    ),
                    d.ipsec_auth.name(),
                )
                .text_field("username", "User name", d.username.clone())
                .pick_field(
                    "ca",
                    "CA certificate (optional)",
                    certificate(CERT_FILES),
                    d.ca.clone(),
                )
                .pick_field(
                    "cert",
                    "Client certificate (certificate login)",
                    certificate(CERT_FILES),
                    d.cert.clone(),
                )
                .pick_field(
                    "key",
                    "Private key (certificate login)",
                    certificate(KEY_FILES),
                    d.key.clone(),
                ),
        };
        dialogs::with_buttons(s.check_field("all-users", ALL_USERS, d.all_users), "Add")
    }

    pub fn answer(mut self: Box<VpnFlow>, mut r: DialogResult) -> VpnNext {
        self.error = None;
        let text = |r: &DialogResult, k: &str| r.text(k).unwrap_or_default().trim().to_string();
        if !self.chosen {
            if let Some(k) = r.text("vpn-kind").and_then(|t| t.parse::<vpn::Kind>().ok()) {
                self.draft = vpn::Draft::new(k);
            }
            self.chosen = true;
            if let Err(e) = self.draft.kind.require_plugin() {
                self.error = Some(e.to_string());
                self.chosen = false;
            }
            return VpnNext::Ask(self);
        }
        let d = &mut self.draft;
        d.name = text(&r, "name");
        d.server = text(&r, "server");
        d.port = text(&r, "port");
        d.addresses = text(&r, "addresses");
        d.dns = text(&r, "dns");
        d.peer_key = text(&r, "peer-key");
        d.allowed_ips = text(&r, "allowed-ips");
        d.mtu = text(&r, "mtu");
        d.username = text(&r, "username");
        d.ca = text(&r, "ca");
        d.cert = text(&r, "cert");
        d.key = text(&r, "key");
        d.tcp = r.bool("tcp").unwrap_or(false);
        d.encrypted_key = r.bool("encrypted-key").unwrap_or(false);
        d.all_users = r.bool("all-users").unwrap_or(false);
        if let Some(a) = r.text("auth") {
            d.openvpn_auth = a.parse().unwrap_or(d.openvpn_auth);
            d.ipsec_auth = a.parse().unwrap_or(d.ipsec_auth);
        }
        d.private_key = r
            .take_text("private-key")
            .map_or_else(Secret::default, Secret::new);
        d.preshared_key = r
            .take_text("preshared-key")
            .map_or_else(Secret::default, Secret::new);
        match self.draft.clone().build() {
            Ok(spec) => VpnNext::Run(Box::new(Op::VpnAdd {
                spec: Box::new(spec),
            })),
            Err(e) => {
                self.error = Some(e.to_string());
                VpnNext::Ask(self)
            }
        }
    }
}

pub enum ConnNext {
    Ask(Box<ConnFlow>),
    Run(Box<Op>),
}

pub struct ConnFlow {
    uuid: String,
    name: String,
    draft: conn::Draft,
    error: Option<String>,
}

impl ConnFlow {
    pub fn start(saved: conn::Saved) -> Box<ConnFlow> {
        Box::new(ConnFlow {
            draft: conn::Draft::of(&saved.props),
            uuid: saved.uuid,
            name: saved.name,
            error: None,
        })
    }

    pub fn spec(&self) -> DialogSpec {
        let d = &self.draft;
        let body = match &self.error {
            Some(e) => format!("{e}\n\nChanges apply the next time the connection starts."),
            None => "Changes apply the next time the connection starts.".to_string(),
        };
        let s = DialogSpec::new(self.name.clone(), DialogBody::Text(body))
            .check_field("autoconnect", "Connect automatically", d.autoconnect)
            .pick_field(
                "metered",
                "Data use",
                choice(
                    conn::Metered::ALL,
                    conn::Metered::name,
                    conn::Metered::label,
                ),
                d.metered.name(),
            )
            .pick_field(
                "method4",
                "IPv4 address",
                choice(conn::Method::ALL, conn::Method::name, conn::Method::label),
                d.ipv4.method.name(),
            )
            .text_field(
                "address4",
                "IPv4 address with prefix (manual), such as 192.168.1.20/24",
                d.ipv4.address.clone(),
            )
            .text_field("gateway4", "IPv4 gateway (manual)", d.ipv4.gateway.clone())
            .pick_field(
                "method6",
                "IPv6 address",
                choice(conn::Method::ALL, conn::Method::name, conn::Method::label),
                d.ipv6.method.name(),
            )
            .text_field(
                "address6",
                "IPv6 address with prefix (manual), such as fd00::20/64",
                d.ipv6.address.clone(),
            )
            .text_field("gateway6", "IPv6 gateway (manual)", d.ipv6.gateway.clone())
            .text_field(
                "dns",
                "DNS servers (comma separated, empty for automatic)",
                d.dns.clone(),
            )
            .pick_field(
                "mac",
                "Hardware address",
                choice(conn::Mac::ALL, conn::Mac::name, conn::Mac::label),
                d.mac.name(),
            )
            .text_field("mtu", "MTU (empty for automatic)", d.mtu.clone())
            .text_field(
                "pac",
                "Proxy auto-config address (empty for none)",
                d.pac.clone(),
            );
        dialogs::with_buttons(s, "Save")
    }

    pub fn answer(mut self: Box<ConnFlow>, r: DialogResult) -> ConnNext {
        let text = |k: &str| r.text(k).unwrap_or_default().trim().to_string();
        let d = &mut self.draft;
        d.autoconnect = r.bool("autoconnect").unwrap_or(d.autoconnect);
        d.metered = text("metered").parse().unwrap_or(d.metered);
        d.ipv4.method = text("method4").parse().unwrap_or(d.ipv4.method);
        d.ipv6.method = text("method6").parse().unwrap_or(d.ipv6.method);
        d.mac = text("mac").parse().unwrap_or(d.mac);
        d.ipv4.address = text("address4");
        d.ipv4.gateway = text("gateway4");
        d.ipv6.address = text("address6");
        d.ipv6.gateway = text("gateway6");
        d.dns = text("dns");
        d.mtu = text("mtu");
        d.pac = text("pac");
        match self.draft.build() {
            Ok(props) => ConnNext::Run(Box::new(Op::ConnectionApply {
                uuid: self.uuid.clone(),
                props: Box::new(props),
            })),
            Err(e) => {
                self.error = Some(e.to_string());
                ConnNext::Ask(self)
            }
        }
    }
}

pub fn hotspot_spec() -> DialogSpec {
    let s = DialogSpec::new(
        "Share this connection",
        DialogBody::Text(
            "Turns this computer into a Wi-Fi access point that shares its internet connection. Leave the password empty to have a strong one made for you.".into(),
        ),
    )
    .text_field("ssid", "Network name", "")
    .password_field("password", "Password (12 to 63 characters, or empty)");
    dialogs::with_buttons(s, "Start")
}

pub fn hotspot_op(device: String, r: &mut DialogResult) -> Result<Op, String> {
    let ssid = r.text("ssid").unwrap_or_default().trim().to_string();
    let typed = r.take_text("password").unwrap_or_default();
    let password = if typed.is_empty() {
        conn::generate_password().ok_or("The system could not make a random password.")?
    } else {
        Secret::new(typed)
    };
    conn::hotspot_settings(&ssid, &password).map_err(|e| e.to_string())?;
    Ok(Op::Hotspot {
        device,
        ssid,
        password,
    })
}
