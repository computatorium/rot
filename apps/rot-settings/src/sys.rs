use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

pub const TIMER: &str = rot_core::helper::UPDATE_TIMER;

fn capture(cmd: Cmd, what: &str) -> Result<String, String> {
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("{what}: {e:#}"))?;
    if f.success() {
        Ok(f.stdout_str())
    } else {
        Err(f.describe_failure(what))
    }
}

pub fn rot_json(args: &[&str]) -> Result<serde_json::Value, String> {
    let cmd = Cmd::tool("rot")
        .map_err(|e| format!("the rot command is not installed: {e:#}"))?
        .args(args)
        .arg("--json");
    let what = format!("rot {}", args.join(" "));
    let out = capture(cmd, &what)?;
    serde_json::from_str(&out).map_err(|e| format!("{what}: unreadable output: {e}"))
}

pub fn theme_apply() -> Result<(), String> {
    let cmd = Cmd::tool("rot")
        .map_err(|e| format!("the rot command is not installed: {e:#}"))?
        .args(["theme", "apply"]);
    capture(cmd, "rot theme apply").map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitState {
    Enabled,
    Disabled,
    NotInstalled,
    Other(String),
}

pub fn parse_unit_state(stdout: &str, stderr: &str) -> UnitState {
    match stdout.trim() {
        "enabled" | "enabled-runtime" => UnitState::Enabled,
        "disabled" => UnitState::Disabled,
        "" if !stderr.trim().is_empty() => UnitState::NotInstalled,
        "not-found" => UnitState::NotInstalled,
        "" => UnitState::Other("unknown".into()),
        other => UnitState::Other(other.to_string()),
    }
}

pub const FIREWALL: &str = "nftables.service";

fn unit_state(unit: &str) -> Result<UnitState, String> {
    let cmd = Cmd::tool("systemctl")
        .map_err(|e| format!("systemctl: {e:#}"))?
        .args(["is-enabled", unit]);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("systemctl is-enabled: {e:#}"))?;
    Ok(parse_unit_state(&f.stdout_str(), &f.stderr_str()))
}

pub fn timer_state() -> Result<UnitState, String> {
    unit_state(TIMER)
}

pub fn firewall_state() -> Result<UnitState, String> {
    unit_state(FIREWALL)
}

pub fn set_firewall(on: bool) -> Result<(), String> {
    let verb = if on { "enable" } else { "disable" };
    let cmd = Cmd::tool("systemctl")
        .map_err(|e| format!("systemctl: {e:#}"))?
        .args([verb, "--now", FIREWALL]);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("systemctl {verb}: {e:#}"))?;
    if f.success() {
        Ok(())
    } else {
        Err(f.describe_failure("systemctl"))
    }
}

pub fn restart_unit(unit: &str) -> Result<(), String> {
    let cmd = Cmd::tool("systemctl")
        .map_err(|e| format!("systemctl: {e:#}"))?
        .args(["--user", "restart", unit]);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("systemctl restart: {e:#}"))?;
    if f.success() {
        Ok(())
    } else {
        Err(f.describe_failure("systemctl"))
    }
}

pub fn set_timer(enable: bool) -> Result<(), String> {
    let verb = if enable { "enable" } else { "disable" };
    rot_core::helper::run(&["update-timer", verb], None).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeState {
    pub timezone: String,
    pub local: String,
    pub ntp: bool,
    pub can_ntp: bool,
    pub synchronized: bool,
}

pub fn parse_time_state(text: &str) -> TimeState {
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('=')))
            .unwrap_or_default()
            .trim()
    };
    let yes = |k: &str| get(k) == "yes";
    TimeState {
        timezone: get("Timezone").to_string(),
        local: get("TimeUSec").to_string(),
        ntp: yes("NTP"),
        can_ntp: yes("CanNTP"),
        synchronized: yes("NTPSynchronized"),
    }
}

pub fn time_state() -> Result<TimeState, String> {
    let cmd = Cmd::tool("timedatectl")
        .map_err(|e| format!("timedatectl: {e:#}"))?
        .arg("show");
    capture(cmd, "timedatectl show").map(|t| parse_time_state(&t))
}

pub fn set_ntp(on: bool) -> Result<(), String> {
    let cmd = Cmd::tool("timedatectl")
        .map_err(|e| format!("timedatectl: {e:#}"))?
        .args(["set-ntp", if on { "true" } else { "false" }]);
    capture(cmd, "timedatectl set-ntp").map(|_| ())
}

pub fn set_timezone(zone: &str) -> Result<(), String> {
    if zone.is_empty() || zone.starts_with('-') || zone.chars().any(char::is_control) {
        return Err(format!("{zone:?} is not a time zone name"));
    }
    let cmd = Cmd::tool("timedatectl")
        .map_err(|e| format!("timedatectl: {e:#}"))?
        .args(["set-timezone", "--", zone]);
    capture(cmd, "timedatectl set-timezone").map(|_| ())
}

pub fn wm_reload(sock: &Path) -> Result<(), String> {
    use rot_desktop::wm;
    match wm::request_at(
        sock,
        serde_json::json!({"request": "action", "action": "reload"}),
    ) {
        Ok(_) => Ok(()),
        Err(wm::Error::Refused(why)) => Err(format!("rot-wm kept its old configuration: {why}")),
        Err(e) => Err(e.to_string()),
    }
}

const USER_UNIT_DIRS: [&str; 2] = ["/etc/systemd/user", "/usr/lib/systemd/user"];

pub fn user_unit(schema: &rot_core::schema::Schema) -> Option<String> {
    let unit = match schema.app() {
        Some(app) => format!("{app}.service"),
        None => format!("rot-{}.service", schema.component()),
    };
    USER_UNIT_DIRS
        .iter()
        .any(|d| std::path::Path::new(d).join(&unit).is_file())
        .then_some(unit)
}

pub fn log_out() -> Result<(), String> {
    rot_desktop::wm::action("exit")
        .map(|_| ())
        .map_err(|e| format!("log out: {e}"))
}
