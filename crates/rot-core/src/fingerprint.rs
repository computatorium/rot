use std::path::Path;

use rot_sys::fsutil;

pub const LOCK: &str = "/etc/pam.d/swaylock";

const INCLUDE: &str = "auth       include    rot-fingerprint";
const DEFAULT: &str = "#%PAM-1.0\nauth include login\n";

fn is_ours(line: &str) -> bool {
    let mut w = line.split_whitespace();
    (w.next(), w.next(), w.next(), w.next())
        == (Some("auth"), Some("include"), Some("rot-fingerprint"), None)
}

fn read() -> Result<String, String> {
    fsutil::read_opt(Path::new(LOCK))
        .map(|t| t.unwrap_or_else(|| DEFAULT.to_string()))
        .map_err(|e| format!("{LOCK}: {e:#}"))
}

pub fn lock_enabled() -> bool {
    read().is_ok_and(|t| t.lines().any(is_ours))
}

pub fn render(current: &str, on: bool) -> String {
    let mut lines: Vec<&str> = current.lines().filter(|l| !is_ours(l)).collect();
    if on {
        let at = lines
            .iter()
            .position(|l| l.trim_start().starts_with("auth"))
            .unwrap_or(lines.len());
        lines.insert(at, INCLUDE);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub fn set_lock(on: bool) -> Result<(), String> {
    let text = render(&read()?, on);
    fsutil::atomic_write(Path::new(LOCK), text.as_bytes(), 0o644)
        .map_err(|e| format!("{LOCK}: {e:#}"))
}
