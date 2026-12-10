use std::time::Duration;

use anyhow::{Result, bail};
use clap::Args;
use rot_sys::cancel::CancelToken;
use rot_vault::autotype;

use super::{Ctx, Target, entry_id};

const DEFAULT_DELAY_MS: u64 = 2000;

#[derive(Args)]
pub struct Type {
    #[command(flatten)]
    target: Target,
    #[arg(long, value_name = "MS", default_value_t = DEFAULT_DELAY_MS)]
    delay: u64,
    #[arg(long, value_name = "TITLE")]
    window: Option<String>,
    #[arg(long, value_name = "SEQUENCE")]
    sequence: Option<String>,
}

pub fn run(ctx: &Ctx, a: &Type) -> Result<()> {
    let session = ctx.session()?;
    let id = entry_id(&session, &a.target.reference())?;
    session.autotype(id, a.window.as_deref(), a.sequence.as_deref())?;
    eprintln!(
        "Typing into the focused window in {} ms; press Ctrl+C to cancel.",
        a.delay
    );
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    if cancel.wait_timeout(Duration::from_millis(a.delay)) {
        bail!("auto-type was cancelled");
    }
    let steps = session.autotype(id, a.window.as_deref(), a.sequence.as_deref())?;
    autotype::run(&steps, &cancel)?;
    Ok(())
}
