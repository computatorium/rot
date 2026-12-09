use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;

pub const TOOL: &str = "lp";

pub fn available() -> bool {
    rot_sys::tools::find(TOOL).is_some()
}

pub fn run(path: &Path, range: &str, copies: u32) -> Result<String, String> {
    let mut cmd = Cmd::tool(TOOL)
        .map_err(|e| format!("{e:#}"))?
        .arg("-n")
        .arg(copies.max(1).to_string());
    if !range.trim().is_empty() {
        cmd = cmd.arg("-P").arg(range.trim());
    }
    let done = cmd
        .arg(path)
        .capture(&CancelToken::new())
        .map_err(|e| format!("{e:#}"))?;
    if done.success() {
        Ok(done.stdout_str().trim().to_string())
    } else {
        Err(done.describe_failure(TOOL))
    }
}
