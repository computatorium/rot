use std::collections::{BTreeMap, BTreeSet};

use rot_core::boot::Platform;
use rot_core::catalog::Catalog;
use rot_storage::{EspChoice, Filesystem, Ids, Mode, Request, Risk, Swap};
use rot_sys::secret::Secret;

use crate::secure::Firmware;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallConfig {
    pub hostname: String,
    pub user: User,

    pub locale: String,

    #[serde(default)]
    pub extra_locales: Vec<String>,

    pub keymap: String,

    pub timezone: String,

    pub profile: String,

    #[serde(default)]
    pub add_groups: BTreeSet<String>,
    #[serde(default)]
    pub remove_groups: BTreeSet<String>,

    #[serde(default)]
    pub exclude_packages: BTreeSet<String>,

    #[serde(default)]
    pub desktop: Option<String>,

    #[serde(default)]
    pub multilib: bool,

    #[serde(default = "yes")]
    pub update_check: bool,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rot_repo: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<StorageChoice>,

    #[serde(default, skip_serializing_if = "SecurityChoice::is_default")]
    pub security: SecurityChoice,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecurityChoice {
    #[serde(default)]
    pub secure_boot: bool,
    #[serde(default)]
    pub tpm2_unlock: bool,
}

impl SecurityChoice {
    pub fn is_default(&self) -> bool {
        *self == SecurityChoice::default()
    }
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StorageChoice {
    pub mode: Mode,

    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub filesystem: Filesystem,
    #[serde(default)]
    pub encrypt: bool,
    #[serde(default)]
    pub swap: Swap,
    #[serde(default)]
    pub esp: EspChoice,

    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<Risk>,
}

impl StorageChoice {
    pub fn new(mode: Mode) -> StorageChoice {
        StorageChoice {
            mode,
            size: None,
            filesystem: Filesystem::default(),
            encrypt: false,
            swap: Swap::default(),
            esp: EspChoice::default(),
            accept: Vec::new(),
        }
    }

    pub fn request(&self, ids: Ids) -> Request {
        let mut r = Request::new(self.mode.clone(), ids);
        r.size = self.size;
        r.filesystem = self.filesystem;
        r.encrypt = self.encrypt;
        r.swap = self.swap;
        r.esp = self.esp.clone();
        r.accept = self.accept.clone();
        r
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub name: String,
    #[serde(default)]
    pub full_name: String,

    #[serde(default = "yes")]
    pub admin: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub platform: Option<Platform>,
    pub locales: BTreeSet<String>,

    pub charsets: BTreeMap<String, String>,
    pub timezones: BTreeSet<String>,
    pub keymaps: BTreeSet<String>,
    pub firmware: Firmware,
}

impl Facts {
    pub fn platform_id(&self) -> &'static str {
        self.platform.map_or("", Platform::id)
    }
}

const RESERVED_USERS: &[&str] = &[
    "root",
    "bin",
    "daemon",
    "mail",
    "ftp",
    "http",
    "nobody",
    "dbus",
    "polkitd",
    "systemd-network",
    "systemd-resolve",
    "systemd-timesync",
    "systemd-coredump",
    "systemd-oom",
    "uuidd",
    "alpm",
    "git",
    "rot-update",
    "greeter",
    "greetd",
    "rtkit",
    "avahi",
    "colord",
    "cups",
    "geoclue",
    "usbmux",
    "flatpak",
    "dnsmasq",
    "ntp",
    "nm-openconnect",
    "nm-openvpn",
    "nvidia-persistenced",
    "saned",
    "tss",
    "sddm",
    "gdm",
    "lightdm",
    "bluetooth",
    "brltty",
    "named",
    "unbound",
    "dhcpcd",
    "sshd",
    "snapper",
    "lp",
    "games",
    "ollama",
    "pipewire",
    "pulse",
    "gnome-remote-desktop",
];

pub fn valid_username(n: &str) -> bool {
    let mut b = n.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase() || c == b'_')
        && n.len() <= 32
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

pub const MIN_PASSPHRASE: usize = 8;

pub fn check_username(n: &str) -> Result<(), String> {
    if !valid_username(n) {
        return Err(format!(
            "{n:?}: use lowercase letters, digits, '_' or '-', starting with a letter"
        ));
    }
    if RESERVED_USERS.contains(&n) {
        return Err(format!("{n:?} is reserved for the system"));
    }
    Ok(())
}

pub fn check_password(p: &Secret) -> Result<(), String> {
    if p.expose().trim().is_empty() {
        return Err("A password cannot be blank.".into());
    }
    if p.expose().contains(['\n', '\r']) {
        return Err("A password cannot contain a line break.".into());
    }
    Ok(())
}

pub fn check_passphrase(p: &Secret) -> Result<(), String> {
    if p.len_chars() < MIN_PASSPHRASE {
        return Err(format!(
            "Use a passphrase of at least {MIN_PASSPHRASE} characters."
        ));
    }
    if p.expose().contains(['\n', '\r']) {
        return Err("A passphrase cannot contain a line break.".into());
    }
    Ok(())
}

pub fn valid_hostname(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 64
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

impl InstallConfig {
    pub fn validate(&self, catalog: &Catalog, facts: &Facts) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut bad = |k: &str, m: String| out.push((k.to_string(), m));
        if !valid_hostname(&self.hostname) {
            bad(
                "hostname",
                format!(
                    "{:?} is not a valid host name (letters, digits, '-', dots between labels)",
                    self.hostname
                ),
            );
        }
        if let Err(m) = check_username(&self.user.name) {
            bad("user.name", m);
        }
        if self.user.full_name.contains([':', '\n']) {
            bad(
                "user.full_name",
                "must not contain ':' or line breaks".into(),
            );
        }
        for l in std::iter::once(&self.locale).chain(&self.extra_locales) {
            if !facts.locales.contains(l) {
                bad("locale", format!("{l:?} is not a supported locale"));
            }
        }
        if !facts.timezones.contains(&self.timezone) {
            bad(
                "timezone",
                format!("{:?} is not a known time zone", self.timezone),
            );
        }
        if !facts.keymaps.contains(&self.keymap) {
            bad(
                "keymap",
                format!("{:?} is not a known console keymap", self.keymap),
            );
        }
        match catalog.profile(&self.profile) {
            None => bad("profile", format!("unknown profile {:?}", self.profile)),
            Some(_) => {
                for g in self.add_groups.iter().chain(&self.remove_groups) {
                    match catalog.group(g) {
                        None => bad("groups", format!("unknown group {g:?}")),
                        Some(grp) if grp.required && self.remove_groups.contains(g) => {
                            bad("groups", format!("{g} is required and cannot be removed"))
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        let required: BTreeSet<&str> = catalog
            .groups
            .iter()
            .filter(|g| g.required)
            .flat_map(|g| g.all_packages())
            .map(|(p, _)| p)
            .collect();
        for p in &self.exclude_packages {
            if required.contains(p.as_str()) {
                bad(
                    "exclude_packages",
                    format!("{p} belongs to a required group and cannot be left out"),
                );
            }
        }
        if self.user.admin && self.exclude_packages.contains("sudo") {
            bad(
                "exclude_packages",
                "sudo cannot be left out while the first user is an administrator (root is locked)"
                    .into(),
            );
        }
        if let Some(r) = &self.rot_repo
            && (!["https://", "http://", "file:///"]
                .iter()
                .any(|p| r.starts_with(p))
                || r.contains(char::is_whitespace))
        {
            bad(
                "rot_repo",
                "must be an http(s):// or file:/// URL without spaces".into(),
            );
        }
        if let Some(d) = self.desktop.as_ref().filter(|d| *d != NO_DESKTOP) {
            match catalog.desktop(d) {
                None => bad("desktop", format!("unknown desktop {d:?}")),
                Some(d) if !d.available_on(facts.platform_id()) => bad(
                    "desktop",
                    format!("{} is not available on {}", d.name, facts.platform_id()),
                ),
                Some(_) => {}
            }
        }
        if self.multilib && facts.platform != Some(Platform::Pc) {
            bad("multilib", "multilib exists only on x86_64".into());
        }
        let encrypted = self.storage.as_ref().is_some_and(|s| s.encrypt);
        if self.security.secure_boot && !facts.firmware.setup_mode {
            bad(
                "security.secure_boot",
                "Secure Boot can be set up only while the firmware is in setup mode (clear its Secure Boot keys in the firmware settings); after installing, `sudo rot secureboot enable` does the same".into(),
            );
        }
        if self.security.tpm2_unlock && !encrypted {
            bad(
                "security.tpm2_unlock",
                "TPM unlock needs disk encryption (storage.encrypt)".into(),
            );
        }
        if self.security.tpm2_unlock && !facts.firmware.tpm2 {
            bad(
                "security.tpm2_unlock",
                "this computer has no TPM 2.0 device".into(),
            );
        }
        out
    }

    pub fn groups(&self, catalog: &Catalog) -> Vec<String> {
        let Some(p) = catalog.profile(&self.profile) else {
            return Vec::new();
        };
        let mut v: Vec<String> = p
            .groups
            .iter()
            .filter(|g| !self.remove_groups.contains(*g))
            .cloned()
            .collect();
        for g in &self.add_groups {
            if !v.contains(g) {
                v.push(g.clone());
            }
        }
        v
    }

    pub fn desktop<'a>(&'a self, catalog: &'a Catalog) -> Option<&'a str> {
        match self.desktop.as_deref() {
            Some(NO_DESKTOP) => None,
            Some(d) => Some(d),
            None => catalog.profile(&self.profile)?.desktop.as_deref(),
        }
    }
}

pub const NO_DESKTOP: &str = "none";
