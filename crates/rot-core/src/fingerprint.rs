use std::path::Path;

use rot_sys::fsutil;

pub const STACK: &str = "/etc/pam.d/rot-fingerprint";
pub const LOCK: &str = "/etc/pam.d/swaylock";

const STACK_ON: &str = "#%PAM-1.0\nauth sufficient pam_fprintd.so max-tries=1 timeout=10\n";
const LOCK_ON: &str = "#%PAM-1.0\nauth include rot-fingerprint\nauth include login\n";
const LOCK_OFF: &str = "#%PAM-1.0\nauth include login\n";

pub fn lock_enabled() -> bool {
    fsutil::read_opt(Path::new(STACK))
        .ok()
        .flatten()
        .is_some_and(|t| t.contains("pam_fprintd"))
}

pub fn set_lock(on: bool) -> Result<(), String> {
    let write = |path: &str, text: &str| {
        fsutil::atomic_write(Path::new(path), text.as_bytes(), 0o644)
            .map_err(|e| format!("{path}: {e:#}"))
    };
    if on {
        write(STACK, STACK_ON)?;
        write(LOCK, LOCK_ON)
    } else {
        write(LOCK, LOCK_OFF)?;
        match std::fs::remove_file(STACK) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{STACK}: {e}")),
            _ => Ok(()),
        }
    }
}
