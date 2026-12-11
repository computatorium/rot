use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use rot_core::boot::KernelImage;
use rot_core::boot::{self, Loader};
use rot_core::cli::{confirm, declined, emit};
use rot_core::fmt;
use rot_core::usage;
use rot_install::recovery;
use rot_install::secure::{self, Firmware, Op};
use rot_sys::fsutil;
use rot_sys::process::Cmd;

const PRESETS: &str = "/etc/mkinitcpio.d";

#[derive(Subcommand)]
pub enum SecureBootCmd {
    #[command(
        about = "Show the Secure Boot state",
        long_about = "Show whether the computer started in UEFI mode, whether Secure Boot is active, whether the firmware is in setup mode and whether there is a TPM 2.0."
    )]
    Status,

    #[command(
        about = "Set up Secure Boot with Rot's own keys",
        long_about = "Create Rot's Secure Boot keys, enroll them together with Microsoft's, build signed unified kernel images and install a signed systemd-boot. Needs root, systemd-boot with the EFI partition at /boot, and a firmware in setup mode (clear the Secure Boot keys in the firmware settings first). Restart afterwards and make sure Secure Boot is on.",
        after_help = "Example:\n  sudo rot secureboot enable"
    )]
    Enable,
}

impl SecureBootCmd {
    pub fn reports(&self) -> bool {
        matches!(self, SecureBootCmd::Status)
    }
}

pub fn run(json: bool, yes: bool, cmd: SecureBootCmd) -> Result<()> {
    match cmd {
        SecureBootCmd::Status => emit(json, &Firmware::read(), print),
        SecureBootCmd::Enable => enable(yes),
    }
}

fn yes_no(v: bool) -> String {
    if v { "yes" } else { "no" }.into()
}

fn print(f: &Firmware) {
    print!(
        "{}",
        fmt::kv(&[
            ("UEFI firmware", yes_no(f.uefi)),
            ("Secure Boot active", yes_no(f.enabled)),
            ("Firmware in setup mode", yes_no(f.setup_mode)),
            ("TPM 2.0", yes_no(f.tpm2)),
        ])
    );
}

pub fn need_root(what: &str) -> Result<()> {
    if !rot_sys::tools::is_root() {
        usage!("{what} needs root; run it with sudo");
    }
    Ok(())
}

fn kernels() -> Result<Vec<KernelImage>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(PRESETS).with_context(|| format!("reading {PRESETS}"))? {
        let path = entry?.path();
        if let Some(k) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".preset"))
            .and_then(KernelImage::for_package)
        {
            out.push(k);
        }
    }
    out.sort_by(|a, b| a.package.cmp(&b.package));
    if out.is_empty() {
        bail!("no kernel preset was found in {PRESETS}");
    }
    Ok(out)
}

fn efi_arch() -> Result<&'static str> {
    match rot_sys::hw::system::current_platform() {
        Some(p) => Ok(rot_core::boot::EfiArch::of(p).suffix()),
        None => bail!(
            "Secure Boot setup is not available on {}",
            std::env::consts::ARCH
        ),
    }
}

fn step_op(s: rot_storage::Step) -> Op {
    Op::Run {
        what: s.label,
        argv: std::iter::once(s.program).chain(s.args).collect(),
        secret: false,
    }
}

pub fn execute(question: &str, ops: &[Op], yes: bool) -> Result<()> {
    if run_ops(question, ops, yes)?
        && !recovery::rescue_safe()
        && let Some(step) = recovery::rescue_withdrawal()
    {
        run_ops(&step.label.clone(), &[step_op(step)], true)?;
    }
    Ok(())
}

fn run_ops(question: &str, ops: &[Op], yes: bool) -> Result<bool> {
    for op in ops {
        match op {
            Op::Write { path, .. } => eprintln!("Write {path}"),
            Op::Run { what, .. } => eprintln!("{what}"),
        }
    }
    if !confirm(question, yes)? {
        declined();
        return Ok(false);
    }
    for op in ops {
        match op {
            Op::Write {
                path,
                contents,
                mode,
            } => fsutil::atomic_write(Path::new(path), contents.as_bytes(), *mode)
                .with_context(|| format!("writing {path}"))?,
            Op::Run { what, argv, .. } => {
                eprintln!("Running: {what}");
                let Some((program, args)) = argv.split_first() else {
                    continue;
                };
                let status = Cmd::tool(program)?
                    .args(args)
                    .interactive()
                    .unbounded()
                    .run_attached(&rot_sys::cancel::CancelToken::new())?;
                if !status.success() {
                    bail!(
                        "{what} failed ({}); the steps before it were applied, run the command again after fixing the cause",
                        rot_sys::process::describe_status(status)
                    );
                }
            }
        }
    }
    Ok(true)
}

pub fn pacman(packages: &[&str]) -> Op {
    Op::Run {
        what: format!(
            "Install {} (a full system upgrade, after a snapshot)",
            packages.join(" ")
        ),
        argv: [rot_core::helper::PATH, "pacman-install"]
            .iter()
            .chain(packages)
            .map(|a| a.to_string())
            .collect(),
        secret: false,
    }
}

fn enable(yes: bool) -> Result<()> {
    need_root("setting up Secure Boot")?;
    let fw = Firmware::read();
    if !fw.uefi {
        usage!("this computer did not start in UEFI mode, so Secure Boot is not available");
    }
    if !fw.setup_mode {
        usage!(
            "the firmware is not in setup mode. Open the firmware settings, clear or delete the Secure Boot keys (\"Reset to setup mode\"), start Rot again and repeat this command"
        );
    }
    let info = boot::inspect();
    let own_esp = info
        .esp
        .as_ref()
        .is_some_and(|s| s.mount == Path::new("/boot"));
    if info.loader != Loader::SystemdBoot || !own_esp {
        usage!(
            "Secure Boot setup needs systemd-boot with the EFI system partition mounted at /boot"
        );
    }
    let kernels = kernels()?;
    let arch = efi_arch()?;
    let mut ops = vec![pacman(&secure::SECURE_BOOT_PACKAGES)];
    ops.extend(secure::key_ops(arch));
    ops.extend(secure::uki_ops(&kernels));
    ops.push(secure::retire_entries(&kernels));
    ops.extend(recovery::known_good_removal().into_iter().map(step_op));
    ops.push(Op::Run {
        what: "Build the signed unified kernel images".into(),
        argv: vec!["mkinitcpio".into(), "-P".into()],
        secret: false,
    });
    ops.extend(secure::sign_ops(&kernels));
    ops.push(Op::Run {
        what: "Install the signed systemd-boot".into(),
        argv: vec![
            "bootctl".into(),
            "install".into(),
            "--esp-path=/boot".into(),
        ],
        secret: false,
    });
    if let Some(first) = kernels.first() {
        ops.push(Op::Run {
            what: "Boot the signed image by default".into(),
            argv: vec![
                "bootctl".into(),
                "set-default".into(),
                first.uki_name(false),
            ],
            secret: false,
        });
    }
    execute(
        "Create Rot's Secure Boot keys, enroll them with Microsoft's, and switch to signed unified kernel images?",
        &ops,
        yes,
    )?;
    eprintln!(
        "Done. Restart and make sure Secure Boot is enabled in the firmware settings. If the disk is encrypted, `sudo rot encryption tpm` then binds it to the TPM."
    );
    Ok(())
}
