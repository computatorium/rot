use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;
use rot_core::usage;
use rot_vault::interchange::{self, Format};

use super::Ctx;

#[derive(Args)]
pub struct Export {
    file: PathBuf,
    #[arg(
        long,
        value_name = "FORMAT",
        help = "keepass-xml, keepass-csv or bitwarden-json"
    )]
    format: String,
    #[arg(long)]
    yes_plaintext: bool,
}

pub fn run(ctx: &Ctx, a: &Export) -> Result<()> {
    let Some(fmt) = Format::from_name(&a.format) else {
        usage!(
            "unknown format {:?}; export keepass-xml, keepass-csv or bitwarden-json",
            a.format
        );
    };
    if !a.yes_plaintext {
        usage!("an export writes every password unencrypted; pass --yes-plaintext to confirm");
    }
    if a.file.exists() {
        bail!("{} already exists", a.file.display());
    }
    let session = ctx.session()?;
    interchange::export(&session, &fmt, &a.file)?;
    eprintln!(
        "Wrote {} as {} with mode 0600; it is not encrypted, so delete it when done",
        a.file.display(),
        fmt.name()
    );
    Ok(())
}
