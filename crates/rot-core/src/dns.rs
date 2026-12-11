use std::path::Path;

use crate::service::{self, Manager};

pub const DROP_IN: &str = "/etc/systemd/resolved.conf.d/60-rot-dns-over-tls.conf";
pub const RESOLVED: &str = "systemd-resolved.service";

rot_base::named! {
    #[derive(Default)]
    pub enum Mode {
        Off = "off",
        #[default]
        Opportunistic = "opportunistic",
        Strict = "strict",
    }
}

impl Mode {
    fn resolved(self) -> &'static str {
        match self {
            Mode::Off => "no",
            Mode::Opportunistic => "opportunistic",
            Mode::Strict => "yes",
        }
    }
}

pub fn apply(mode: Mode) -> Result<(), String> {
    let dest = Path::new(DROP_IN);
    let text = format!("[Resolve]\nDNSOverTLS={}\n", mode.resolved());
    rot_sys::fsutil::atomic_write(dest, text.as_bytes(), 0o644)
        .map_err(|e| format!("{DROP_IN}: {e:#}"))?;
    service::restart(Manager::System, RESOLVED)
}

pub fn request(mode: Mode) -> Result<(), String> {
    crate::helper::run(&["dns-over-tls", mode.name()], None).map(|_| ())
}
