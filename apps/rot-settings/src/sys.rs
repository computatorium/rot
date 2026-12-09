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

pub fn open_file(path: &Path) -> Result<(), String> {
    rot_desktop::launch::open_path(path).map_err(|e| format!("{e:#}"))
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
