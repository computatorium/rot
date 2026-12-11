use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use rot_core::greeter::{Greeter, Kind, split_words};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, shell_quote};
use tracing::{info, warn};

const SOFTWARE_RENDER: &str = "ROT_WM_SOFTWARE_RENDER";
const COUNTER: &str = "/run/rot-greeter/failures";
const FALLBACK_AFTER: u32 = 3;
const FALLBACK_GREETING: &str = "The graphical login failed repeatedly, so this is the text login. The graphical login is tried again at the next sign-in screen.";
const BACKOFF_STEP: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub struct RendererFailed;

impl std::fmt::Display for RendererFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the primary GPU could not be initialized")
    }
}

impl std::error::Error for RendererFailed {}

fn failures() -> u32 {
    rot_sys::fsutil::read_opt(Path::new(COUNTER))
        .ok()
        .flatten()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

fn record(count: u32) {
    let written =
        rot_sys::fsutil::atomic_write(Path::new(COUNTER), count.to_string().as_bytes(), 0o644);
    if let Err(e) = written {
        warn!(error = %format!("{e:#}"), "cannot record the greeter start");
    }
}

pub fn begin_greeter(command: &[String]) {
    if std::env::var_os(SOFTWARE_RENDER).is_some() {
        return;
    }
    let failed = failures();
    if failed >= FALLBACK_AFTER
        && let Err(e) = start_text_greeter(command)
    {
        warn!(error = %format!("{e:#}"), "the text greeter could not be started");
    }
    if failed > 0 {
        let wait = (BACKOFF_STEP * failed).min(BACKOFF_MAX);
        info!(
            failed,
            wait_s = wait.as_secs(),
            "waiting before starting the greeter again"
        );
        CancelToken::new().wait_timeout(wait);
    }
    record(failed + 1);
}

pub fn greeter_succeeded() {
    record(0);
}

fn start_text_greeter(command: &[String]) -> Result<()> {
    let line = ["rot-wm", "--greeter"]
        .into_iter()
        .map(str::to_string)
        .chain(command.iter().cloned())
        .map(|w| shell_quote(&w))
        .collect::<Vec<_>>()
        .join(" ");
    let mut greeter = Greeter::parse(&line)
        .map_err(anyhow::Error::msg)?
        .into_kind(Kind::Tuigreet);
    greeter
        .rest
        .extend(["--greeting".to_string(), FALLBACK_GREETING.to_string()]);
    let text = greeter.render();
    let words = split_words(&text).map_err(anyhow::Error::msg)?;
    let (program, args) = words
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("the text greeter command is empty"))?;
    warn!("the greeter failed repeatedly; starting the text greeter");
    record(FALLBACK_AFTER - 1);
    Err(Cmd::tool(program)?.args(args).exec())
}

pub fn retry_in_software(error: &anyhow::Error) -> Option<anyhow::Error> {
    if error.downcast_ref::<RendererFailed>().is_none()
        || std::env::var_os(SOFTWARE_RENDER).is_some()
    {
        return None;
    }
    warn!("the hardware renderer failed; restarting with software rendering");
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return Some(e.into()),
    };
    let cmd = Cmd::path(exe)
        .args(std::env::args_os().skip(1))
        .env(SOFTWARE_RENDER, "1")
        .env("LIBGL_ALWAYS_SOFTWARE", "1")
        .env("GALLIUM_DRIVER", "llvmpipe");
    Some(cmd.exec())
}
