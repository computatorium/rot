use rot_core::schema::{PathKind, Ty};
use rot_desktop::nm::Security;
use rot_desktop::nm_eap::{Draft, Eap, Kind, Phase2, Validation};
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

fn choice<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str, label: impl Fn(T) -> &'static str) -> Ty {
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
            target,
            stage: Stage::Choose,
            draft: Draft::new(Kind::Peap, Validation::System),
            error: None,
        })
    }

    pub fn spec(&self) -> DialogSpec {
        spec(self.target.label(), self.stage, &self.draft, self.error.as_deref())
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
                eap,
            },
            Target::Wired { device, name } => Op::WiredEnterprise {
                device: device.clone(),
                name: name.clone(),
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
    })
}

pub fn spec(network: &str, stage: Stage, draft: &Draft, error: Option<&str>) -> DialogSpec {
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
        Stage::Details => details(s, draft),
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
            .pick_field(CERT, "Client certificate", certificate(CERT_FILES), draft.client_cert.clone())
            .pick_field(KEY, "Private key", certificate(KEY_FILES), draft.private_key.clone())
            .password_field(KEY_PASSWORD, "Private key password (if it has one)");
    }
    match draft.validation {
        Validation::System => s.text_field(
            DOMAIN,
            "Server name the certificate must carry",
            draft.domain.clone(),
        ),
        Validation::CaFile => s
            .pick_field(CA, "CA certificate", certificate(CERT_FILES), draft.ca_file.clone())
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
    if let Some(v) = r.text(VALIDATION).and_then(|t| t.parse::<Validation>().ok()) {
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
