use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Args;
use rot_sys::fsutil;
use rot_vault::{NewVault, Session};

use super::Ctx;
use super::unlock::compose;

const DEFAULT_NAME: &str = "Rot Vault";

#[derive(Args)]
pub struct Init {
    #[arg(long, value_name = "NAME")]
    name: Option<String>,
}

fn default_path() -> Result<PathBuf> {
    Ok(fsutil::xdg_data_home()?
        .join("rot")
        .join("secrets")
        .join("vault.kdbx"))
}

pub fn run(ctx: &Ctx, a: &Init) -> Result<()> {
    let path = match ctx.vault_path() {
        Ok(p) => p,
        Err(_) => default_path()?,
    };
    let password = ctx.new_password()?;
    let key = compose(password.as_ref(), ctx.key_file().as_deref())?;
    let name = a.name.clone().unwrap_or_else(|| {
        path.file_stem().map_or_else(
            || DEFAULT_NAME.to_string(),
            |s| s.to_string_lossy().into_owned(),
        )
    });
    Session::create(&path, key, NewVault { name }, ctx.backup()?)
        .with_context(|| format!("creating {}", path.display()))?;
    eprintln!("Created {}", path.display());
    eprintln!("Set vault.path to this file in the configuration to use it without --vault.");
    Ok(())
}
