use std::io::IsTerminal;

use anyhow::{Result, bail};
use clap::Args;
use rot_core::cli::emit;
use serde::Serialize;

use super::{Ctx, Target, copy_secret, entry_id_any};

#[derive(Args)]
pub struct Totp {
    #[command(flatten)]
    target: Target,
    #[arg(short = 'c', long)]
    copy: bool,
}

#[derive(Serialize)]
struct Code {
    code: String,
    period: u32,
    valid_until: i64,
}

pub fn run(ctx: &Ctx, a: &Totp) -> Result<()> {
    let session = ctx.session()?;
    let id = entry_id_any(&session, &a.target.reference())?;
    let now = rot_core::fmt::now();
    let Some(code) = session.totp(id, now) else {
        bail!("the entry has no one-time password");
    };
    if a.copy {
        return copy_secret(&code.code);
    }
    let out = Code {
        code: code.code,
        period: code.period,
        valid_until: code.valid_until,
    };
    emit(ctx.json(), &out, |c| {
        if std::io::stdout().is_terminal() {
            println!("{}  (valid for {}s)", c.code, (c.valid_until - now).max(0));
        } else {
            println!("{}", c.code);
        }
    })
}
