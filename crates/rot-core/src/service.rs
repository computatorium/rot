use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    System,
    User,
}

fn systemctl(m: Manager, args: &[&str]) -> Option<(bool, String)> {
    let mut c = Cmd::tool("systemctl").ok()?.env("LC_ALL", "C");
    if m == Manager::User {
        rot_sys::fsutil::xdg_runtime_dir()?;
        c = c.arg("--user");
    }
    let f = c
        .args(["--no-pager"])
        .args(args)
        .capture(&CancelToken::new())
        .ok()?;
    Some((f.success(), f.stdout_str()))
}

pub fn parse_failed(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            l.split_whitespace()
                .find(|w| *w != "●" && *w != "*")
                .map(String::from)
        })
        .collect()
}

pub fn failed(m: Manager) -> Vec<String> {
    systemctl(m, &["--failed", "--plain", "--no-legend"])
        .map(|(_, out)| parse_failed(&out))
        .unwrap_or_default()
}

pub fn active_state(m: Manager, unit: &str) -> Option<String> {
    systemctl(m, &["is-active", "--", unit]).map(|(_, out)| out.trim().to_string())
}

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

pub fn set_enabled(m: Manager, unit: &str, on: bool) -> Result<(), String> {
    let verb = if on { "enable" } else { "disable" };
    match systemctl(m, &[verb, "--now", "--", unit]) {
        Some((true, _)) => Ok(()),
        Some((false, _)) => Err(format!("systemctl {verb} {unit} failed")),
        None => Err("systemctl is not available".to_string()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub enum UnitState {
    Enabled,
    Disabled,
    NotInstalled,
    Other(String),
}

pub fn unit_state(m: Manager, unit: &str) -> Result<UnitState, String> {
    let state = enabled_state(m, unit).ok_or_else(|| "systemctl is not available".to_string())?;
    Ok(match state.as_str() {
        "enabled" | "enabled-runtime" => UnitState::Enabled,
        "disabled" => UnitState::Disabled,
        "not-found" => UnitState::NotInstalled,
        other => UnitState::Other(other.to_string()),
    })
}

pub fn restart(m: Manager, unit: &str) -> Result<(), String> {
    match systemctl(m, &["restart", "--", unit]) {
        Some((true, _)) => Ok(()),
        Some((false, _)) => Err(format!("systemctl restart {unit} failed")),
        None => Err("systemctl is not available".to_string()),
    }
}
