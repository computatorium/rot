use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

pub const PATH: &str = "/usr/lib/rot/rot-helper";
pub const UPDATE_TIMER: &str = "rot-update-check.timer";
pub const MAX_INPUT: u64 = 64 << 10;
pub const REFUSED: &str = "Authorization was cancelled or refused; nothing was changed.";

pub fn update_timer(on: bool) -> Result<(), String> {
    run(
        &["update-timer", if on { "enable" } else { "disable" }],
        None,
    )
    .map(|_| ())
}

pub fn argv(args: &[&str]) -> Result<Vec<String>, String> {
    if rot_sys::tools::find("pkexec").is_none() {
        return Err("pkexec (polkit) is not installed; nothing was changed.".into());
    }
    if !Path::new(PATH).is_file() {
        return Err(format!(
            "{PATH} is missing (package rot-cli); nothing was changed."
        ));
    }
    Ok(["pkexec", PATH]
        .iter()
        .chain(args)
        .map(|s| s.to_string())
        .collect())
}

pub fn run(args: &[&str], stdin: Option<&[u8]>) -> Result<String, String> {
    let argv = argv(args)?;
    let (program, rest) = argv.split_first().ok_or("empty helper command")?;
    let mut cmd = Cmd::tool(program)
        .map_err(|e| format!("{program}: {e:#}"))?
        .args(rest)
        .env("LC_ALL", "C");
    if let Some(bytes) = stdin {
        cmd = cmd.stdin_bytes(bytes);
    }
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("rot-helper: {e:#}"))?;
    if f.success() {
        return Ok(f.stdout_str());
    }
    match f.status.code() {
        Some(126 | 127) => Err(REFUSED.into()),
        _ => {
            let err = f.stderr_str();
            let msg = err.trim();
            if msg.is_empty() {
                Err(f.describe_failure("rot-helper"))
            } else {
                Err(msg.to_string())
            }
        }
    }
}
