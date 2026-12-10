use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;
use rot_sys::fsutil;

const KEY_FILE_MODE: u32 = 0o400;

#[derive(Args)]
pub struct KeyFile {
    path: PathBuf,
}

pub fn run(a: &KeyFile) -> Result<()> {
    if a.path.exists() {
        bail!("{} already exists", a.path.display());
    }
    let bytes = rot_kdbx::keyfile::generate_v2()?;
    fsutil::atomic_write(&a.path, &bytes, KEY_FILE_MODE)?;
    eprintln!("Created key file {}", a.path.display());
    eprintln!("Keep a copy somewhere safe: without it the vault cannot be opened.");
    Ok(())
}
