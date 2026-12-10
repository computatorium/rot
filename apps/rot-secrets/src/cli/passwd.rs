use std::path::PathBuf;

use anyhow::Result;
use clap::Args;

use super::Ctx;
use super::unlock::{ask_new, compose};

#[derive(Args)]
pub struct Passwd {
    #[arg(long, value_name = "FILE")]
    new_key_file: Option<PathBuf>,
    #[arg(long)]
    drop_key_file: bool,
}

pub fn run(ctx: &Ctx, a: &Passwd) -> Result<()> {
    let mut session = ctx.session()?;
    let password = ask_new("New vault password: ")?;
    let key_file = if a.drop_key_file {
        None
    } else {
        a.new_key_file.clone().or_else(|| ctx.key_file())
    };
    session.change_key(compose(Some(&password), key_file.as_deref())?)?;
    super::save(&mut session)?;
    eprintln!("Vault password changed");
    Ok(())
}
