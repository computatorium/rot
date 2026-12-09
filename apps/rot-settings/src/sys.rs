//! Everything Settings asks of the rest of the system: the `rot` command,
//! systemd, polkit, the compositor's IPC socket. Programs are started by
//! absolute path with an argument vector, never through a shell.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

pub const TIMER: &str = "rot-update-check.timer";

// These calls block (`rot news` fetches, polkit waits for a password): the
// window runs them on worker threads (see `Job` in app.rs), never on the UI
// thread.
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

/// `rot <args> --json` parsed.
pub fn rot_json(args: &[&str]) -> Result<serde_json::Value, String> {
    let cmd = Cmd::tool("rot")
        .map_err(|e| format!("the rot command is not installed: {e:#}"))?
        .args(args)
        .arg("--json");
    let what = format!("rot {}", args.join(" "));
    let out = capture(cmd, &what)?;
    serde_json::from_str(&out).map_err(|e| format!("{what}: unreadable output: {e}"))
}

/// Re-render terminal, bar and notification themes after a change.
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

/// Parse the output of `systemctl is-enabled`.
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

/// The command a user can run themselves.
pub fn timer_command(enable: bool) -> String {
    let verb = if enable {
        "enable --now"
    } else {
        "disable --now"
    };
    format!("sudo systemctl {verb} {TIMER}")
}

/// Enable or disable the update timer through polkit. Without `pkexec` the
/// error names the exact command to run; Settings never runs sudo.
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

/// Open a file with the desktop's handler without waiting for it.
pub fn open_file(path: &Path) -> Result<(), String> {
    let xdg = rot_sys::tools::find("xdg-open")
        .ok_or("xdg-open is not installed (package xdg-utils); open the file in an editor")?;
    let path = path.to_string_lossy();
    spawn(&xdg, &[&path])
}

/// Start a program without waiting for it (output discarded).
pub fn spawn(program: &Path, args: &[&str]) -> Result<(), String> {
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Ask the running compositor to re-read `wm.toml`.
pub fn wm_reload(sock: &Path) -> Result<(), String> {
    let mut s =
        UnixStream::connect(sock).map_err(|e| format!("rot-wm socket {}: {e}", sock.display()))?;
    let t = Some(Duration::from_secs(2));
    let _ = s.set_read_timeout(t);
    let _ = s.set_write_timeout(t);
    s.write_all(b"{\"v\":1,\"request\":\"action\",\"action\":\"reload\"}\n")
        .map_err(|e| format!("rot-wm socket: {e}"))?;
    let mut line = String::new();
    BufReader::new(s)
        .read_line(&mut line)
        .map_err(|e| format!("rot-wm did not answer: {e}"))?;
    reload_reply(&line)
}

/// Interpret rot-wm's `{"v":1,"ok":…}` reply.
pub fn reload_reply(line: &str) -> Result<(), String> {
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|_| "rot-wm sent an unreadable reply".to_string())?;
    if v.get("ok") == Some(&serde_json::Value::Bool(true)) {
        Ok(())
    } else {
        Err(format!(
            "rot-wm kept its old configuration: {}",
            v.get("error")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("reload failed")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_state_parsing() {
        assert_eq!(parse_timer_state("enabled\n", ""), TimerState::Enabled);
        assert_eq!(parse_timer_state("disabled\n", ""), TimerState::Disabled);
        assert_eq!(
            parse_timer_state("", "Failed to get unit file state: No such file"),
            TimerState::NotInstalled
        );
        assert_eq!(
            parse_timer_state("masked\n", ""),
            TimerState::Other("masked".into())
        );
    }

    #[test]
    fn exact_commands_are_shown() {
        assert_eq!(
            timer_command(true),
            "sudo systemctl enable --now rot-update-check.timer"
        );
        assert!(timer_command(false).contains("disable --now"));
    }

    #[test]
    fn reload_replies() {
        assert!(reload_reply(r#"{"v":1,"ok":true,"data":null}"#).is_ok());
        let e = reload_reply(r#"{"v":1,"ok":false,"error":"bad gaps"}"#).unwrap_err();
        assert!(e.contains("bad gaps"));
        assert!(reload_reply("garbage").is_err());
    }
}
