use std::time::Duration;

use anyhow::{Result, bail};

use crate::cancel::CancelToken;
use crate::process::Cmd;
use crate::secret::Secret;

const HAND_OFF: Duration = Duration::from_secs(10);
const TOOL: &str = "wl-copy";

pub fn copy(mime: &str, data: impl Into<Vec<u8>>) -> Result<()> {
    hand_off(Cmd::tool(TOOL)?.args(["--type", mime]).stdin_bytes(data))
}

pub fn copy_text(text: &str) -> Result<()> {
    hand_off(Cmd::tool(TOOL)?.stdin_bytes(text.as_bytes()))
}

pub fn copy_secret_once(text: Secret) -> Result<()> {
    hand_off(
        Cmd::tool(TOOL)?
            .args(["--paste-once", "--type", "text/plain"])
            .stdin_secret(text),
    )
}

fn hand_off(cmd: Cmd) -> Result<()> {
    let done = cmd
        .timeout(HAND_OFF)
        .capture_detaching(&CancelToken::new())?;
    if !done.success() {
        bail!("{}", done.describe_failure(TOOL));
    }
    Ok(())
}
