use std::path::Path;

use rot_sys::fsutil;
use serde::Serialize;

use crate::files::{self, Kernel};
use crate::recovery;

const EFIVARS: &str = "/sys/firmware/efi/efivars";
const EFI_GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
const TPM_NODE: &str = "/sys/class/tpmrm/tpmrm0";

pub const PCR_PRIVATE_KEY: &str = "/etc/systemd/tpm2-pcr-private-key.pem";
pub const PCR_PUBLIC_KEY: &str = "/etc/systemd/tpm2-pcr-public-key.pem";
pub const UKI_CONF: &str = "/etc/kernel/uki.conf";
pub const UKI_DIR: &str = "/boot/EFI/Linux";
pub const KERNEL_CMDLINE: &str = "/etc/kernel/cmdline";

pub const SECURE_BOOT_PACKAGES: [&str; 2] = ["sbctl", "systemd-ukify"];
pub const TPM_PACKAGES: [&str; 1] = ["tpm2-tss"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Firmware {
    pub uefi: bool,
    pub setup_mode: bool,
    pub enabled: bool,
    pub tpm2: bool,
}

impl Firmware {
    pub fn read() -> Firmware {
        let flag = |name: &str| {
            let path = format!("{EFIVARS}/{name}-{EFI_GLOBAL}");
            fsutil::read_bytes_capped(Path::new(&path), 16)
                .ok()
                .and_then(|b| b.last().copied())
                == Some(1)
        };
        Firmware {
            uefi: Path::new(EFIVARS).is_dir(),
            setup_mode: flag("SetupMode"),
            enabled: flag("SecureBoot"),
            tpm2: Path::new(TPM_NODE).exists(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Write {
        path: String,
        contents: String,
        mode: u32,
    },
    Run {
        what: String,
        argv: Vec<String>,
        secret: bool,
    },
}

fn run(what: &str, program: &str, args: &[&str]) -> Op {
    Op::Run {
        what: what.into(),
        argv: std::iter::once(program)
            .chain(args.iter().copied())
            .map(String::from)
            .collect(),
        secret: false,
    }
}

pub fn uki_path(kernel: &Kernel, fallback: bool) -> String {
    format!("{UKI_DIR}/{}", kernel.uki_name(fallback))
}

pub fn uki_conf() -> String {
    format!(
        "[UKI]\nSecureBootPrivateKey=/var/lib/sbctl/keys/db/db.key\nSecureBootCertificate=/var/lib/sbctl/keys/db/db.pem\nPCRPrivateKey={PCR_PRIVATE_KEY}\nPCRPublicKey={PCR_PUBLIC_KEY}\n"
    )
}

pub fn key_ops(efi_arch: &str) -> Vec<Op> {
    let loader = format!("/usr/lib/systemd/boot/efi/systemd-boot{efi_arch}.efi");
    let signed = format!("{loader}.signed");
    vec![
        run("Create the Secure Boot keys", "sbctl", &["create-keys"]),
        run(
            "Enroll the Secure Boot keys with Microsoft's, so option ROMs and other systems keep working",
            "sbctl",
            &["enroll-keys", "--microsoft"],
        ),
        run(
            "Sign systemd-boot",
            "sbctl",
            &["sign", "--save", "--output", &signed, &loader],
        ),
    ]
}

pub fn uki_ops(kernels: &[Kernel]) -> Vec<Op> {
    let mut v = vec![
        Op::Write {
            path: UKI_CONF.into(),
            contents: uki_conf(),
            mode: 0o644,
        },
        run(
            "Create the key that signs the TPM measurements of the kernel image",
            "ukify",
            &[
                "genkey",
                &format!("--pcr-private-key={PCR_PRIVATE_KEY}"),
                &format!("--pcr-public-key={PCR_PUBLIC_KEY}"),
            ],
        ),
        run(
            "Keep the measurement signing key private",
            "chmod",
            &["0600", PCR_PRIVATE_KEY],
        ),
        run(
            "Create the directory of the unified kernel images",
            "install",
            &["-d", "-m", "0755", UKI_DIR],
        ),
    ];
    for k in kernels {
        v.push(Op::Write {
            path: format!("/etc/mkinitcpio.d/{}.preset", k.preset()),
            contents: files::mkinitcpio_preset(k, true),
            mode: 0o644,
        });
    }
    v
}

pub fn sign_ops(kernels: &[Kernel]) -> Vec<Op> {
    kernels
        .iter()
        .flat_map(|k| [(k, false), (k, true)])
        .map(|(k, fallback)| {
            run(
                &format!("Sign {}", k.uki_name(fallback)),
                "sbctl",
                &["sign", "--save", &uki_path(k, fallback)],
            )
        })
        .collect()
}

pub fn retire_entries(kernels: &[Kernel]) -> Op {
    let mut argv: Vec<String> = vec!["rm".into(), "-rf".into(), "--".into()];
    for name in [recovery::RESCUE_ENTRY, recovery::KNOWN_GOOD_ENTRY] {
        argv.push(format!("{}/{name}", recovery::ENTRIES));
    }
    argv.push(recovery::KNOWN_GOOD_DIR.into());
    for k in kernels {
        for fallback in [false, true] {
            argv.push(format!("{}/{}", recovery::ENTRIES, k.entry_name(fallback)));
            argv.push(format!(
                "/boot/{}{}.img",
                k.initramfs,
                if fallback { "-fallback" } else { "" }
            ));
        }
    }
    Op::Run {
        what: "Remove the boot entries and initramfs images that are not signed".into(),
        argv,
        secret: false,
    }
}

pub fn luks_device(cmdline: &str) -> Option<String> {
    cmdline
        .split_whitespace()
        .find_map(|w| w.strip_prefix("rd.luks.name="))
        .and_then(|v| v.split_once('='))
        .map(|(uuid, _)| format!("/dev/disk/by-uuid/{uuid}"))
}

pub fn tpm_op(device: &str, unified: bool, with_secret: bool) -> Op {
    let mut argv: Vec<String> = [
        "systemd-cryptenroll",
        "--wipe-slot=tpm2",
        "--tpm2-device=auto",
        "--tpm2-pcrs=7",
    ]
    .iter()
    .map(|a| a.to_string())
    .collect();
    if unified {
        argv.push(format!("--tpm2-public-key={PCR_PUBLIC_KEY}"));
        argv.push("--tpm2-public-key-pcrs=11".into());
    }
    if with_secret {
        argv.push("--unlock-key-file=/dev/stdin".into());
    }
    argv.push(device.into());
    Op::Run {
        what: "Unlock the disk automatically with this computer's TPM (the passphrase still works)"
            .into(),
        argv,
        secret: with_secret,
    }
}
