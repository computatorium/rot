use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

pub const TIMER: &str = "rot-update-check.timer";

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
pub enum TimerState {
    Enabled,
    Disabled,
    NotInstalled,
    Other(String),
}

pub fn parse_timer_state(stdout: &str, stderr: &str) -> TimerState {
    match stdout.trim() {
        "enabled" | "enabled-runtime" => TimerState::Enabled,
        "disabled" => TimerState::Disabled,
        "" if !stderr.trim().is_empty() => TimerState::NotInstalled,
        "not-found" => TimerState::NotInstalled,
        "" => TimerState::Other("unknown".into()),
        other => TimerState::Other(other.to_string()),
    }
}

pub fn timer_state() -> Result<TimerState, String> {
    let cmd = Cmd::tool("systemctl")
        .map_err(|e| format!("systemctl: {e:#}"))?
        .args(["is-enabled", TIMER]);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("systemctl is-enabled: {e:#}"))?;
    Ok(parse_timer_state(&f.stdout_str(), &f.stderr_str()))
}

pub fn timer_command(enable: bool) -> String {
    let verb = if enable {
        "enable --now"
    } else {
        "disable --now"
    };
    format!("sudo systemctl {verb} {TIMER}")
}

pub fn set_timer(enable: bool) -> Result<(), String> {
    let Ok(pkexec) = Cmd::tool("pkexec") else {
        return Err(format!(
            "pkexec (polkit) is not installed. Run this in a terminal: {}",
            timer_command(enable)
        ));
    };
    let systemctl = Cmd::tool("systemctl").map_err(|e| format!("systemctl: {e:#}"))?;
    let verb = if enable { "enable" } else { "disable" };
    let cmd = pkexec.arg(systemctl.program()).args([verb, "--now", TIMER]);
    capture(cmd, &format!("systemctl {verb} {TIMER}")).map(|_| ())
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
