use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use rot_sys::secret::Secret;
use zbus::zvariant::Value;

pub type Section = HashMap<&'static str, Value<'static>>;

const MAX_DOMAIN: usize = 253;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EapError {
    #[error("enter the user name (identity) your network administrator gave you")]
    NoIdentity,
    #[error("enter the password for this network")]
    NoPassword,
    #[error("{0} is not an existing file; choose it with the file picker")]
    NotAFile(String),
    #[error(
        "validating with the system certificates needs the server name the certificate must carry (for example radius.example.edu); enter it, or choose a CA certificate file"
    )]
    NoDomain,
    #[error("{0:?} is not a valid server name (letters, digits, dots and hyphens only)")]
    BadDomain(String),
    #[error("a CA certificate file is needed to validate the server; choose one, or pick another validation")]
    NoCa,
    #[error("a client certificate and a private key are both needed for TLS")]
    NoClientCertificate,
    #[error("{phase2} cannot be used inside {method}; choose one of: {allowed}")]
    Phase2 {
        method: &'static str,
        phase2: &'static str,
        allowed: String,
    },
    #[error("{0} is not a known {1}")]
    Unknown(String, &'static str),
}

macro_rules! named {
    ($ty:ident, $what:literal, { $($variant:ident => $name:literal, $label:literal;)+ }) => {
        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$variant),+];

            pub fn name(self) -> &'static str {
                match self { $($ty::$variant => $name),+ }
            }

            pub fn label(self) -> &'static str {
                match self { $($ty::$variant => $label),+ }
            }
        }

        impl FromStr for $ty {
            type Err = EapError;

            fn from_str(s: &str) -> Result<$ty, EapError> {
                $ty::ALL
                    .iter()
                    .copied()
                    .find(|v| v.name().eq_ignore_ascii_case(s.trim()))
                    .ok_or_else(|| EapError::Unknown(s.to_string(), $what))
            }
        }
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Peap,
    Ttls,
    Tls,
}

named!(Kind, "authentication method", {
    Peap => "peap", "PEAP (user name and password)";
    Ttls => "ttls", "Tunnelled TLS (user name and password)";
    Tls => "tls", "TLS (client certificate)";
});

impl Kind {
    pub fn phase2(self) -> &'static [Phase2] {
        match self {
            Kind::Peap => &[Phase2::MsChapV2, Phase2::Gtc],
            Kind::Ttls => &[Phase2::MsChapV2, Phase2::Pap],
            Kind::Tls => &[],
        }
    }

    pub fn uses_password(self) -> bool {
        self != Kind::Tls
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase2 {
    MsChapV2,
    Pap,
    Gtc,
}

named!(Phase2, "inner authentication", {
    MsChapV2 => "mschapv2", "MSCHAPv2";
    Pap => "pap", "PAP";
    Gtc => "gtc", "GTC";
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Validation {
    System,
    CaFile,
    Unvalidated,
}

named!(Validation, "certificate validation", {
    System => "system", "Use the system certificates";
    CaFile => "ca-file", "Choose a CA certificate file";
    Unvalidated => "none", "Do not validate the server (insecure)";
});

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub kind: Kind,
    pub phase2: Phase2,
    pub identity: String,
    pub anonymous_identity: String,
    pub password: Secret,
    pub validation: Validation,
    pub ca_file: String,
    pub domain: String,
    pub client_cert: String,
    pub private_key: String,
    pub key_password: Secret,
}

impl Draft {
    pub fn new(kind: Kind, validation: Validation) -> Draft {
        Draft {
            kind,
            phase2: kind.phase2().first().copied().unwrap_or(Phase2::MsChapV2),
            identity: String::new(),
            anonymous_identity: String::new(),
            password: Secret::default(),
            validation,
            ca_file: String::new(),
            domain: String::new(),
            client_cert: String::new(),
            private_key: String::new(),
            key_password: Secret::default(),
        }
    }

    pub fn build(self) -> Result<Eap, EapError> {
        let identity = self.identity.trim().to_string();
        if identity.is_empty() {
            return Err(EapError::NoIdentity);
        }
        let anonymous_identity = Some(self.anonymous_identity.trim().to_string())
            .filter(|a| !a.is_empty() && self.kind != Kind::Tls);
        let method = match self.kind {
            Kind::Tls => Method::Tls {
                client_cert: file(&self.client_cert).map_err(|_| EapError::NoClientCertificate)?,
                private_key: file(&self.private_key).map_err(|_| EapError::NoClientCertificate)?,
                key_password: Some(self.key_password).filter(|p| !p.is_empty()),
            },
            Kind::Peap | Kind::Ttls => {
                if !self.kind.phase2().contains(&self.phase2) {
                    return Err(EapError::Phase2 {
                        method: self.kind.name(),
                        phase2: self.phase2.label(),
                        allowed: self
                            .kind
                            .phase2()
                            .iter()
                            .map(|p| p.label())
                            .collect::<Vec<_>>()
                            .join(", "),
                    });
                }
                if self.password.is_empty() {
                    return Err(EapError::NoPassword);
                }
                Method::Password {
                    kind: self.kind,
                    phase2: self.phase2,
                    password: self.password,
                }
            }
        };
        let domain = Some(self.domain.trim().to_string()).filter(|d| !d.is_empty());
        if let Some(d) = &domain {
            valid_domain(d)?;
        }
        let trust = match self.validation {
            Validation::System => Trust::System {
                domain: domain.ok_or(EapError::NoDomain)?,
            },
            Validation::CaFile => Trust::File {
                ca: file(&self.ca_file).map_err(|_| EapError::NoCa)?,
                domain,
            },
            Validation::Unvalidated => Trust::Unvalidated,
        };
        Ok(Eap {
            identity,
            anonymous_identity,
            method,
            trust,
        })
    }
}

fn file(text: &str) -> Result<PathBuf, EapError> {
    let p = Path::new(text.trim());
    if p.is_absolute() && p.is_file() {
        Ok(p.to_path_buf())
    } else {
        Err(EapError::NotAFile(text.trim().to_string()))
    }
}

fn valid_domain(d: &str) -> Result<(), EapError> {
    let ok = d.len() <= MAX_DOMAIN
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !d.starts_with(['.', '-'])
        && !d.contains("..");
    if ok {
        Ok(())
    } else {
        Err(EapError::BadDomain(d.to_string()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Method {
    Password {
        kind: Kind,
        phase2: Phase2,
        password: Secret,
    },
    Tls {
        client_cert: PathBuf,
        private_key: PathBuf,
        key_password: Option<Secret>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    System {
        domain: String,
    },
    File {
        ca: PathBuf,
        domain: Option<String>,
    },
    Unvalidated,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Eap {
    pub identity: String,
    pub anonymous_identity: Option<String>,
    pub method: Method,
    pub trust: Trust,
}

pub fn file_url(p: &Path) -> Vec<u8> {
    let mut v = b"file://".to_vec();
    v.extend_from_slice(p.as_os_str().as_encoded_bytes());
    v.push(0);
    v
}

impl Eap {
    pub fn settings(&self) -> Section {
        let mut s = Section::new();
        s.insert("identity", Value::from(self.identity.clone()));
        if let Some(a) = &self.anonymous_identity {
            s.insert("anonymous-identity", Value::from(a.clone()));
        }
        match &self.method {
            Method::Password {
                kind,
                phase2,
                password,
            } => {
                s.insert("eap", Value::from(vec![kind.name().to_string()]));
                s.insert("phase2-auth", Value::from(phase2.name().to_string()));
                s.insert("password", Value::from(password.expose().to_string()));
            }
            Method::Tls {
                client_cert,
                private_key,
                key_password,
            } => {
                s.insert("eap", Value::from(vec![Kind::Tls.name().to_string()]));
                s.insert("client-cert", Value::from(file_url(client_cert)));
                s.insert("private-key", Value::from(file_url(private_key)));
                if let Some(p) = key_password {
                    s.insert(
                        "private-key-password",
                        Value::from(p.expose().to_string()),
                    );
                }
            }
        }
        match &self.trust {
            Trust::System { domain } => {
                s.insert("system-ca-certs", Value::from(true));
                s.insert("domain-suffix-match", Value::from(domain.clone()));
            }
            Trust::File { ca, domain } => {
                s.insert("ca-cert", Value::from(file_url(ca)));
                if let Some(d) = domain {
                    s.insert("domain-suffix-match", Value::from(d.clone()));
                }
            }
            Trust::Unvalidated => {}
        }
        s
    }
}
