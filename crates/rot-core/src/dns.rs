use std::path::Path;

use crate::service::{self, Manager};

pub const DROP_IN: &str = "/etc/systemd/resolved.conf.d/60-rot-dns-over-tls.conf";
pub const RESOLVED: &str = "systemd-resolved.service";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Off,
    Opportunistic,
    Strict,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Opportunistic, Mode::Strict];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Opportunistic => "opportunistic",
            Mode::Strict => "strict",
        }
    }

    pub fn parse(text: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == text)
    }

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
    if mode == Mode::Off {
        match std::fs::remove_file(dest) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{DROP_IN}: {e}")),
        }
        return service::restart(Manager::System, RESOLVED);
    }
    let text = format!("[Resolve]\nDNSOverTLS={}\n", mode.resolved());
    rot_sys::fsutil::atomic_write(dest, text.as_bytes(), 0o644)
        .map_err(|e| format!("{DROP_IN}: {e:#}"))?;
    service::restart(Manager::System, RESOLVED)
}

pub fn request(mode: Mode) -> Result<(), String> {
    crate::helper::run(&["dns-over-tls", mode.name()], None).map(|_| ())
}
