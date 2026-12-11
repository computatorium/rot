use anyhow::{Context, Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_theme::Rgba;
use serde::Deserialize;

#[derive(Deserialize)]
struct Picked {
    r: u8,
    g: u8,
    b: u8,
}

pub fn available() -> bool {
    Cmd::tool("rot-capture").is_ok()
}

pub fn pick() -> Result<Option<Rgba>> {
    let out = Cmd::tool("rot-capture")?
        .args(["pick", "--json"])
        .unbounded()
        .capture(&CancelToken::new())?;
    if !out.success() {
        bail!("{}", out.describe_failure("rot-capture"));
    }
    let picked: Option<Picked> =
        serde_json::from_str(&out.stdout_str()).context("rot-capture answered something else")?;
    Ok(picked.map(|p| Rgba::rgb(p.r, p.g, p.b)))
}
