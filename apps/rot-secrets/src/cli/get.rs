use anyhow::{Result, bail};
use clap::Args;
use rot_vault::view::{NOTES, OTP, PASSWORD, TITLE, URL, USERNAME};

use super::{Ctx, Target, copy_secret, entry_id_any};

#[derive(Args)]
pub struct Get {
    #[command(flatten)]
    target: Target,
    #[arg(long, value_name = "NAME", conflicts_with_all = ["totp", "username", "url"])]
    field: Option<String>,
    #[arg(long, conflicts_with_all = ["username", "url"])]
    totp: bool,
    #[arg(long, conflicts_with = "url")]
    username: bool,
    #[arg(long)]
    url: bool,
    #[arg(short = 'c', long)]
    copy: bool,
}

fn canonical(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "password" => PASSWORD,
        "username" | "user" => USERNAME,
        "url" => URL,
        "notes" => NOTES,
        "title" => TITLE,
        "otp" => OTP,
        _ => name,
    }
    .to_string()
}

pub fn run(ctx: &Ctx, a: &Get) -> Result<()> {
    let session = ctx.session()?;
    let id = entry_id_any(&session, &a.target.reference())?;
    let value = if a.totp {
        match session.totp(id, rot_core::fmt::now()) {
            Some(code) => code.code,
            None => bail!("the entry has no one-time password"),
        }
    } else {
        let name = if a.username {
            USERNAME.to_string()
        } else if a.url {
            URL.to_string()
        } else {
            a.field
                .as_deref()
                .map_or_else(|| PASSWORD.to_string(), canonical)
        };
        match session.reveal(id, &name) {
            Some(secret) => secret.expose().to_string(),
            None => bail!("the entry has no field {name}"),
        }
    };
    if a.copy {
        copy_secret(&value)
    } else {
        println!("{value}");
        Ok(())
    }
}
