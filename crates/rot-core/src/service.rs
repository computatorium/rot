//! systemd unit state through `systemctl` (read-only queries).

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

/// Which service manager to ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    System,
    User,
}

fn systemctl(m: Manager, args: &[&str]) -> Option<(bool, String)> {
    let mut c = Cmd::tool("systemctl").ok()?.env("LC_ALL", "C");
    if m == Manager::User {
        // Without a user session bus there is no user manager to ask.
        std::env::var_os("XDG_RUNTIME_DIR")?;
        c = c.arg("--user");
    }
    let f = c
        .args(["--no-pager"])
        .args(args)
        .capture(&CancelToken::new())
        .ok()?;
    Some((f.success(), f.stdout_str()))
}

/// Parse `systemctl --failed --plain --no-legend` output: unit names.
pub fn parse_failed(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            l.split_whitespace()
                .find(|w| *w != "●" && *w != "*")
                .map(String::from)
        })
        .collect()
}

/// Failed units of a manager (empty when it cannot be asked).
pub fn failed(m: Manager) -> Vec<String> {
    systemctl(m, &["--failed", "--plain", "--no-legend"])
        .map(|(_, out)| parse_failed(&out))
        .unwrap_or_default()
}

/// `systemctl is-active`: `active`, `inactive`, `failed`, … (`None` if
/// systemctl is unavailable).
pub fn active_state(m: Manager, unit: &str) -> Option<String> {
    systemctl(m, &["is-active", "--", unit]).map(|(_, out)| out.trim().to_string())
}

/// `systemctl is-enabled`: `enabled`, `disabled`, `static`, `masked`,
/// `not-found`, … (`None` if systemctl is unavailable).
pub fn enabled_state(m: Manager, unit: &str) -> Option<String> {
    systemctl(m, &["is-enabled", "--", unit]).map(|(_, out)| {
        let s = out.trim();
        if s.is_empty() {
            "not-found".to_string()
        } else {
            s.to_string()
        }
    })
}

/// Whether a unit is enabled (or otherwise started without being enabled:
/// static, indirect, alias, generated).
pub fn is_enabled(m: Manager, unit: &str) -> bool {
    enabled_state(m, unit).is_some_and(|s| {
        matches!(
            s.as_str(),
            "enabled" | "enabled-runtime" | "static" | "indirect" | "alias" | "generated"
        )
    })
}

pub fn is_active(m: Manager, unit: &str) -> bool {
    active_state(m, unit).is_some_and(|s| s == "active")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_units_with_and_without_markers() {
        let out = "● foo.service loaded failed failed Foo\nbar.socket loaded failed failed Bar\n\n";
        assert_eq!(parse_failed(out), ["foo.service", "bar.socket"]);
        assert!(parse_failed("").is_empty());
    }
}
