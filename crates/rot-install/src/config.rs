//! What the user chose. Serializable so unattended installs can be driven
//! from a TOML file (`rot-install --config install.toml`) and so the
//! confirmation screen and the log show exactly what will be done.

use std::collections::{BTreeMap, BTreeSet};

use rot_core::catalog::Catalog;
use rot_storage::{EspChoice, Filesystem, Ids, Mode, Request, Swap};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallConfig {
    pub hostname: String,
    pub user: User,
    /// Primary locale, e.g. `en_US.UTF-8`.
    pub locale: String,
    /// Additional locales to generate.
    #[serde(default)]
    pub extra_locales: Vec<String>,
    /// Console keymap (`us`, `de-latin1`, …); the graphical layout is set
    /// in the desktop's own configuration.
    pub keymap: String,
    /// IANA zone, e.g. `Europe/Berlin`.
    pub timezone: String,
    /// Catalog profile id.
    pub profile: String,
    /// Groups added to / removed from the profile's defaults.
    #[serde(default)]
    pub add_groups: BTreeSet<String>,
    #[serde(default)]
    pub remove_groups: BTreeSet<String>,
    /// Individual packages deselected.
    #[serde(default)]
    pub exclude_packages: BTreeSet<String>,
    /// Desktop session (catalog id); `None` uses the profile's default.
    #[serde(default)]
    pub desktop: Option<String>,
    /// Enable [multilib] (x86_64 only; needed for Steam and 32-bit drivers).
    #[serde(default)]
    pub multilib: bool,
    /// Enable the background update check timer.
    #[serde(default = "yes")]
    pub update_check: bool,
    /// Server for the Rot repository during pacstrap only (for example
    /// `file:///opt/rot/repo`, the copy on the live medium); the installed
    /// system's pacman.conf always names the catalog's servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rot_repo: Option<String>,
    /// Where to install (unattended installs; the TUI fills it in).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<StorageChoice>,
}

fn yes() -> bool {
    true
}

/// The storage part of a request, without the identifiers (those are
/// generated fresh for every plan).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StorageChoice {
    /// `{ kind = "erase", disk = "<stable id>" }`, `{ kind = "alongside", … }`,
    /// `{ kind = "manual", root = "<PARTUUID>" }` or `{ kind = "apple-free" }`.
    pub mode: Mode,
    /// Bytes for Rot (Alongside, AppleFree); absent = the default.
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
        }
    }

    /// The planner request with these choices and `ids`.
    pub fn request(&self, ids: Ids) -> Request {
        let mut r = Request::new(self.mode.clone(), ids);
        r.size = self.size;
        r.filesystem = self.filesystem;
        r.encrypt = self.encrypt;
        r.swap = self.swap;
        r.esp = self.esp.clone();
        r
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    pub name: String,
    #[serde(default)]
    pub full_name: String,
    /// Member of `wheel` with sudo rights.
    #[serde(default = "yes")]
    pub admin: bool,
}

/// Facts about the target the validator needs; gathered from the live
/// system (`/usr/share/i18n/SUPPORTED`, `/usr/share/zoneinfo`, keymaps).
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub platform: String,
    pub locales: BTreeSet<String>,
    /// Charset of each locale, from the same `SUPPORTED` lines.
    pub charsets: BTreeMap<String, String>,
    pub timezones: BTreeSet<String>,
    pub keymaps: BTreeSet<String>,
}

/// Names that must not be used for the first user.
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

/// Lowercase letters, digits, `_` and `-`, starting with a letter or `_`,
/// at most 32 characters (useradd's default NAME_REGEX on Arch).
pub fn valid_username(n: &str) -> bool {
    let mut b = n.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase() || c == b'_')
        && n.len() <= 32
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

/// RFC 1123 host name label(s), at most 64 characters (Linux limit).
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
    /// Every problem, with the field it concerns.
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
        if !valid_username(&self.user.name) {
            bad(
                "user.name",
                format!(
                    "{:?}: use lowercase letters, digits, '_' or '-', starting with a letter",
                    self.user.name
                ),
            );
        } else if RESERVED_USERS.contains(&self.user.name.as_str()) {
            bad(
                "user.name",
                format!("{:?} is reserved for the system", self.user.name),
            );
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
                Some(d) if !d.available_on(&facts.platform) => bad(
                    "desktop",
                    format!("{} is not available on {}", d.name, facts.platform),
                ),
                Some(_) => {}
            }
        }
        if self.multilib && facts.platform != "pc" {
            bad("multilib", "multilib exists only on x86_64".into());
        }
        out
    }

    /// The final group list: profile defaults + additions − removals.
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

    /// The desktop session: explicit choice (`"none"` for none), else the
    /// profile's.
    pub fn desktop<'a>(&'a self, catalog: &'a Catalog) -> Option<&'a str> {
        match self.desktop.as_deref() {
            Some(NO_DESKTOP) => None,
            Some(d) => Some(d),
            None => catalog.profile(&self.profile)?.desktop.as_deref(),
        }
    }
}

/// `desktop = "none"`: no graphical session even if the profile has one.
pub const NO_DESKTOP: &str = "none";

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            platform: "pc".into(),
            locales: ["en_US.UTF-8", "de_DE.UTF-8"].map(String::from).into(),
            charsets: BTreeMap::new(),
            timezones: ["Europe/Berlin", "UTC"].map(String::from).into(),
            keymaps: ["us", "de-latin1"].map(String::from).into(),
        }
    }

    pub fn sample() -> InstallConfig {
        InstallConfig {
            hostname: "rotbox".into(),
            user: User {
                name: "ada".into(),
                full_name: "Ada L".into(),
                admin: true,
            },
            locale: "en_US.UTF-8".into(),
            extra_locales: vec!["de_DE.UTF-8".into()],
            keymap: "us".into(),
            timezone: "Europe/Berlin".into(),
            profile: "standard".into(),
            add_groups: ["gaming".to_string()].into(),
            remove_groups: ["printing".to_string()].into(),
            exclude_packages: BTreeSet::new(),
            desktop: None,
            multilib: true,
            update_check: true,
            rot_repo: None,
            storage: Some(StorageChoice::new(Mode::Erase {
                disk: "serial:x".into(),
            })),
        }
    }

    #[test]
    fn valid_config_and_groups() {
        let c = Catalog::parse(rot_core::catalog::BUILTIN).unwrap();
        let cfg = sample();
        assert!(
            cfg.validate(&c, &facts()).is_empty(),
            "{:?}",
            cfg.validate(&c, &facts())
        );
        let g = cfg.groups(&c);
        assert!(g.contains(&"gaming".into()) && !g.contains(&"printing".into()));
        assert_eq!(cfg.desktop(&c), Some("sway"));
        let toml = toml::to_string(&cfg).unwrap();
        assert_eq!(toml::from_str::<InstallConfig>(&toml).unwrap(), cfg);
    }

    #[test]
    fn rejects_bad_values() {
        let c = Catalog::parse(rot_core::catalog::BUILTIN).unwrap();
        let mut cfg = sample();
        cfg.hostname = "-bad host".into();
        cfg.user.name = "root".into();
        cfg.timezone = "Mars/Olympus".into();
        cfg.remove_groups.insert("base".into());
        cfg.exclude_packages.insert("base".into());
        cfg.exclude_packages.insert("sudo".into());
        let keys: Vec<String> = cfg
            .validate(&c, &facts())
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        for k in [
            "hostname",
            "user.name",
            "timezone",
            "groups",
            "exclude_packages",
        ] {
            assert!(keys.contains(&k.to_string()), "{k} in {keys:?}");
        }
        let mut f = facts();
        f.platform = "apple-silicon".into();
        assert!(
            sample()
                .validate(&c, &f)
                .iter()
                .any(|(k, _)| k == "multilib")
        );
    }

    #[test]
    fn names() {
        assert!(valid_username("ada") && valid_username("_svc") && valid_username("a-1"));
        assert!(!valid_username("Ada") && !valid_username("1a") && !valid_username(""));
        assert!(valid_hostname("rot-box") && valid_hostname("a.b"));
        for n in [
            "greeter",
            "rtkit",
            "avahi",
            "sddm",
            "tss",
            "nvidia-persistenced",
        ] {
            assert!(RESERVED_USERS.contains(&n), "{n}");
        }
        assert!(!valid_hostname("a..b") && !valid_hostname("-x") && !valid_hostname("a_b"));
    }
}
