use crate::install::input::{SecretInput, TextInput};
use crate::install::origin::Suggested;

pub const DEFAULT_HOSTNAME: &str = "rot";

#[derive(Clone, Debug)]
pub struct Account {
    pub full_name: TextInput,
    pub user: TextInput,
    pub password: SecretInput,
    pub confirm: SecretInput,
    pub hostname: TextInput,
}

impl Default for Account {
    fn default() -> Self {
        Account {
            full_name: TextInput::default(),
            user: TextInput::default(),
            password: SecretInput::default(),
            confirm: SecretInput::default(),
            hostname: TextInput::new(DEFAULT_HOSTNAME),
        }
    }
}

const RESERVED_USERS: &[&str] = &[
    "root",
    "bin",
    "daemon",
    "adm",
    "lp",
    "sync",
    "shutdown",
    "halt",
    "mail",
    "news",
    "uucp",
    "operator",
    "games",
    "ftp",
    "nobody",
    "nogroup",
    "users",
    "wheel",
    "audio",
    "video",
    "input",
    "kvm",
    "render",
    "disk",
    "tty",
    "dialout",
    "floppy",
    "cdrom",
    "tape",
    "utmp",
    "messagebus",
    "polkituser",
    "sshd",
    "nscd",
    "nixbld",
    "systemd-network",
    "systemd-resolve",
    "systemd-timesync",
    "systemd-coredump",
    "systemd-oom",
    "avahi",
    "rtkit",
    "pipewire",
    "greeter",
    "sddm",
    "gdm",
    "lightdm",
    "scanner",
    "libvirtd",
    "networkmanager",
    "keys",
    "shadow",
    "uinput",
    "geoclue",
    "colord",
    "cups",
    "podman",
];

impl Account {
    /// Derive a user name from the full name until the user edits it.
    pub fn derive_user(&mut self) {
        if self.user.edited {
            return;
        }
        let first = self
            .full_name
            .trimmed()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_lowercase();
        let derived: String = first
            .chars()
            .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || *c == '_')
            .take(32)
            .collect();
        let derived = derived.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-');
        self.user.set(derived);
    }

    pub fn full_name_error(&self) -> Option<String> {
        let n = self.full_name.as_str();
        if n.contains(':') || n.contains(',') || n.chars().any(char::is_control) {
            return Some("The full name cannot contain ':' or ','.".into());
        }
        if n.chars().count() > 128 {
            return Some("The full name is too long (128 characters at most).".into());
        }
        None
    }

    pub fn user_error(&self) -> Option<String> {
        user_name_error(self.user.trimmed())
    }

    pub fn password_error(&self) -> Option<String> {
        if self.password.is_empty() {
            return Some("Enter a password.".into());
        }
        if self.password.secret != self.confirm.secret {
            return Some(if self.confirm.is_empty() {
                "Enter the password a second time to confirm it.".into()
            } else {
                "The two passwords do not match.".into()
            });
        }
        None
    }

    pub fn password_warning(&self) -> Option<String> {
        (!self.password.is_empty() && self.password.len() < 8).then(|| {
            "Short passwords are easy to guess; 8 or more characters are recommended.".into()
        })
    }

    pub fn hostname_error(&self) -> Option<String> {
        hostname_error(self.hostname.trimmed())
    }
}

pub fn user_name_error(u: &str) -> Option<String> {
    if u.is_empty() {
        return Some("Enter a user name.".into());
    }
    if u.len() > 32 {
        return Some("User names have at most 32 characters.".into());
    }
    let mut chars = u.chars();
    let first = chars.next().unwrap_or('0');
    if !(first.is_ascii_lowercase() || first == '_') {
        return Some("A user name starts with a lowercase letter or '_'.".into());
    }
    if !u
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Some("Use lowercase letters, digits, '-' and '_' only.".into());
    }
    if RESERVED_USERS.contains(&u) || u.starts_with("nixbld") || u.starts_with("systemd-") {
        return Some(format!(
            "\"{u}\" is reserved for the system; choose another name."
        ));
    }
    None
}

pub fn hostname_error(h: &str) -> Option<String> {
    if h.is_empty() {
        return Some("Enter a computer name.".into());
    }
    if h.len() > 63 {
        return Some("Computer names have at most 63 characters.".into());
    }
    if !h
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Some("Use lowercase letters, digits and '-' only.".into());
    }
    if h.starts_with('-') || h.ends_with('-') {
        return Some("A computer name cannot start or end with '-'.".into());
    }
    None
}

#[derive(Clone, Debug)]
pub struct LocaleChoices {
    pub locale: String,
    pub console_keymap: String,
    pub console_keymap_explicit: bool,
    pub xkb_layout: String,
    pub xkb_variant: String,
    pub timezone: String,
}

pub const DEFAULT_LOCALE: &str = "en_US.UTF-8";
pub const DEFAULT_LAYOUT: &str = "us";

impl LocaleChoices {
    pub fn new(timezone: &str) -> Self {
        LocaleChoices {
            locale: DEFAULT_LOCALE.into(),
            console_keymap: DEFAULT_LAYOUT.into(),
            console_keymap_explicit: false,
            xkb_layout: DEFAULT_LAYOUT.into(),
            xkb_variant: String::new(),
            timezone: timezone.to_string(),
        }
    }
}

pub fn detect_timezone() -> Suggested<String> {
    match current_timezone() {
        Some(tz) if !matches!(tz.as_str(), "UTC" | "Etc/UTC" | "Universal" | "Zulu") => {
            Suggested::detected(tz, "the time zone set on this installer")
        }
        _ => Suggested::default("UTC".to_string(), "no time zone is set on this installer"),
    }
}

fn current_timezone() -> Option<String> {
    let target = std::fs::read_link("/etc/localtime").ok()?;
    let s = target.to_string_lossy();
    let idx = s.find("zoneinfo/")?;
    let tz = &s[idx + "zoneinfo/".len()..];
    valid_timezone_name(tz).then(|| tz.to_string())
}

pub fn valid_timezone_name(tz: &str) -> bool {
    !tz.is_empty()
        && !tz.starts_with('/')
        && tz
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
        && tz
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_-+".contains(c))
}

pub fn valid_locale_name(l: &str) -> bool {
    // ll_CC.CODESET@modifier, e.g. en_US.UTF-8, sr_RS.UTF-8@latin, C.UTF-8
    !l.is_empty()
        && l.len() <= 64
        && l.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-@".contains(c))
        && l.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

pub fn valid_keymap_name(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 64
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
}

pub fn valid_xkb_name(k: &str) -> bool {
    k.len() <= 64
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-()".contains(c))
}

#[derive(Clone, Debug)]
pub struct BootChoices {
    pub timeout: u32,
    pub timeout_explicit: bool,
    pub splash: Option<bool>,
    pub autologin: bool,
}

impl Default for BootChoices {
    fn default() -> Self {
        BootChoices {
            timeout: 2,
            timeout_explicit: false,
            splash: None,
            autologin: false,
        }
    }
}

pub const TIMEOUTS: [u32; 7] = [0, 1, 2, 3, 5, 10, 30];

/// Seconds the boot menu waits when other systems share the computer: time to pick one.
pub const SHARED_TIMEOUT: u32 = 5;

impl BootChoices {
    /// The boot menu timeout: the chosen one, or the default for this installation.
    pub fn timeout(&self, shared: bool) -> u32 {
        match (self.timeout_explicit, shared) {
            (false, true) => SHARED_TIMEOUT,
            _ => self.timeout,
        }
    }

    pub fn splash(&self) -> bool {
        self.splash.unwrap_or(true)
    }
}

#[derive(Clone, Debug, Default)]
pub enum ConfigSource {
    #[default]
    Generated,
    Existing {
        flake: TextInput,
        attr: TextInput,
    },
}

impl ConfigSource {
    pub fn is_existing(&self) -> bool {
        matches!(self, ConfigSource::Existing { .. })
    }

    pub fn error(&self) -> Option<String> {
        let ConfigSource::Existing { flake, attr } = self else {
            return None;
        };
        let f = flake.trimmed();
        if f.is_empty() {
            return Some("Enter the host flake: a directory such as /mnt/etc/nixos or a reference such as github:owner/hosts.".into());
        }
        if f.contains('#') {
            return Some("Enter the configuration name separately, without '#'.".into());
        }
        if f.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Some("The flake reference cannot contain spaces.".into());
        }
        let a = attr.trimmed();
        if a.is_empty() {
            return Some("Enter the nixosConfigurations attribute to install.".into());
        }
        if a.contains('"')
            || a.contains('#')
            || a.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Some("The configuration name cannot contain spaces, quotes or '#'.".into());
        }
        None
    }

    pub fn local_path(&self) -> Option<std::path::PathBuf> {
        let ConfigSource::Existing { flake, .. } = self else {
            return None;
        };
        let f = flake.trimmed();
        let p = f.strip_prefix("path:").unwrap_or(f);
        (p.starts_with('/') || p.starts_with("./") || p.starts_with("../"))
            .then(|| std::path::PathBuf::from(p))
    }
}
