use std::path::PathBuf;

use rot_sys::process::Cmd;

use crate::ops::Outcome;

pub fn spec(owner: &str, group: &str) -> Option<String> {
    let clean =
        |s: &str| !s.contains(char::is_whitespace) && !s.contains(':') && !s.starts_with('-');
    if !clean(owner) || !clean(group) || (owner.is_empty() && group.is_empty()) {
        return None;
    }
    Some(if group.is_empty() {
        owner.to_string()
    } else {
        format!("{owner}:{group}")
    })
}

pub fn run(
    paths: &[PathBuf],
    spec: &str,
    recursive: bool,
    stop: &(dyn Fn() -> bool + Sync),
) -> Outcome {
    let mut out = Outcome::default();
    let base = match Cmd::tool("pkexec") {
        Ok(c) => c,
        Err(e) => {
            out.errors.push(format!(
                "{e:#}. Install polkit, which provides pkexec, to change owners."
            ));
            return out;
        }
    };
    let mut cmd = base.arg("chown");
    if recursive {
        cmd = cmd.arg("-R");
    }
    cmd = cmd.arg("--").arg(spec);
    for p in paths {
        cmd = cmd.arg(p);
    }
    match cmd.capture_until(stop) {
        Ok(f) if f.success() => out.done += paths.len() as u64,
        Ok(_) if stop() => out.cancelled = true,
        Ok(f) => out.errors.push(f.describe_failure("changing the owner")),
        Err(e) => out.errors.push(format!("{e:#}")),
    }
    out
}
