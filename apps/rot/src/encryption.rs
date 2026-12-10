use std::path::Path;

use anyhow::{Context, Result};
use clap::Subcommand;
use rot_core::usage;
use rot_install::secure::{self, Firmware};
use rot_sys::fsutil;

use crate::secureboot::{execute, need_root, pacman};

#[derive(Subcommand)]
pub enum EncryptionCmd {
    #[command(
        about = "Unlock the encrypted disk with the TPM",
        long_about = "Bind the encrypted root volume to this computer's TPM 2.0 so it unlocks at boot without a passphrase, as long as the firmware and its Secure Boot keys are unchanged. Asks for the disk passphrase once. The passphrase keeps working. Needs root, and Secure Boot set up first (`rot secureboot enable`).",
        after_help = "Example:\n  sudo rot encryption tpm"
    )]
    Tpm,
}

pub fn run(yes: bool, cmd: EncryptionCmd) -> Result<()> {
    match cmd {
        EncryptionCmd::Tpm => tpm(yes),
    }
}

fn tpm(yes: bool) -> Result<()> {
    need_root("binding the disk to the TPM")?;
    let fw = Firmware::read();
    if !fw.tpm2 {
        usage!("this computer has no TPM 2.0 device");
    }
    let cmdline = fsutil::read_capped(Path::new(secure::KERNEL_CMDLINE), 64 << 10)
        .with_context(|| format!("reading {}", secure::KERNEL_CMDLINE))?;
    let Some(device) = secure::luks_device(&cmdline) else {
        usage!("the root file system is not on an encrypted volume that Rot set up");
    };
    let unified = Path::new(secure::PCR_PUBLIC_KEY).exists();
    let ops = [
        pacman(&secure::TPM_PACKAGES),
        secure::tpm_op(&device, unified, false),
    ];
    execute(
        "Unlock the disk automatically with the TPM? The command asks for the disk passphrase once.",
        &ops,
        yes,
    )
}
