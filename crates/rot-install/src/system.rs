use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, bail};
use rot_core::boot::{ENTRIES, EfiArch, KernelImage, Platform};
use rot_core::catalog::{Catalog, Repository, Selection, Source};
use rot_core::greeter::{self, Greeter};
use rot_storage::plan::{BootLocation, Plan, Role};
use rot_storage::receipt::{RECEIPT_PATH, RECOVERY_DIR, ReceiptState};
use rot_storage::remove::EFI_ENTRY_PREFIX;
use rot_storage::{
    DeviceCheck, Filesystem, Firmware, LUKS_SECRET, Receipt, Step, Swap, write_file_step,
};

use crate::config::{Facts, InstallConfig};
use crate::files::{self, ConfRepo, FsEntry, RootSpec};
use crate::recovery;
use crate::secure::{self, Op};

pub const USER_SECRET: &str = "user";

pub const ROOT_SECRET: &str = "root";

pub const PACSTRAP_CONF: &str = "/run/rot-install/pacman.conf";

pub const PROVISIONAL_RECEIPT: &str = "/run/rot-install/receipt.toml";

pub const PREFLIGHT_DB: &str = "/run/rot-install/db";

pub const KEYRING_REFRESH_DB: &str = "/run/rot-install/keyring";

const ESP_LABEL_ROT: &str = "Rot";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirmwareBoot {
    pub entry: bool,
    pub fallback: bool,
}

pub const LOG_PATH: &str = "/var/log/rot-install.log";

const KERNELS: &[&str] = &[
    "linux",
    "linux-aarch64",
    "linux-asahi",
    "linux-zen",
    "linux-lts",
    "linux-hardened",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bootloader {
    SystemdBoot,

    SystemdBootShared,

    GrubEfi {
        target: &'static str,
        efi_dir: &'static str,
        removable: bool,
    },

    GrubBios {
        disk: String,
    },
}

impl Bootloader {
    pub fn is_grub(&self) -> bool {
        matches!(
            self,
            Bootloader::GrubEfi { .. } | Bootloader::GrubBios { .. }
        )
    }

    pub fn describe(&self) -> String {
        match self {
            Bootloader::SystemdBoot => {
                "Boot loader: systemd-boot on Rot's EFI system partition.".into()
            }
            Bootloader::SystemdBootShared => "Boot loader: systemd-boot in EFI/rot/ on the shared EFI system partition, with its own firmware boot entry; menu entries on Rot's boot partition. Other systems' files are not touched.".into(),
            Bootloader::GrubEfi {
                removable: true, ..
            } => "Boot loader: GRUB as the removable-media loader (EFI/BOOT/BOOTAA64.EFI) on the Asahi EFI system partition, started by U-Boot.".into(),
            Bootloader::GrubEfi { .. } => "Boot loader: GRUB in EFI/rot/ with its own firmware boot entry; it reads the kernels from the root file system.".into(),
            Bootloader::GrubBios { disk } => format!("Boot loader: GRUB for legacy BIOS on {disk}."),
        }
    }
}

pub fn bootloader(plan: &Plan) -> Result<Bootloader, String> {
    let Some(p) = Platform::from_id(&plan.platform) else {
        return Err(format!("unknown platform {:?}", plan.platform));
    };
    let efi_target = EfiArch::of(p).grub_target();
    match (p, plan.firmware, plan.boot) {
        (Platform::Pc, Firmware::Bios, BootLocation::BootPartition) => match &plan.table {
            Some(t) => Ok(Bootloader::GrubBios {
                disk: t.disk.clone(),
            }),
            None => Err("legacy BIOS needs the disk Rot partitions".into()),
        },
        (Platform::Pc | Platform::Arm64, Firmware::Uefi, BootLocation::Esp) => Ok(Bootloader::SystemdBoot),
        (Platform::Pc | Platform::Arm64, Firmware::Uefi, BootLocation::Xbootldr) => {
            Ok(Bootloader::SystemdBootShared)
        }
        (Platform::Pc | Platform::Arm64, Firmware::Uefi, BootLocation::RootFs) => Ok(Bootloader::GrubEfi {
            target: efi_target,
            efi_dir: "/efi",
            removable: false,
        }),
        (Platform::AppleSilicon, _, BootLocation::Esp) => Ok(Bootloader::GrubEfi {
            target: efi_target,
            efi_dir: "/boot",
            removable: true,
        }),
        (Platform::AppleSilicon, _, BootLocation::RootFs) => Err(
            "the Asahi EFI system partition already holds another system's boot loader. U-Boot on Apple Silicon starts only EFI/BOOT/BOOTAA64.EFI, which Rot will not replace; run the Asahi installer again and create a separate UEFI environment for Rot".into(),
        ),
        (p, f, b) => Err(format!(
            "no supported boot loader for {} with {} firmware and kernels in {b:?}",
            p.id(),
            f.id()
        )),
    }
}

#[derive(Clone, Debug, Default)]
pub struct TargetFiles {
    pub preview: bool,

    pub session_exec: Option<String>,

    pub snapper_template: Option<String>,

    pub snapper_confd: Option<String>,

    pub grub_default: Option<String>,

    pub passwd: Option<String>,

    pub installed: BTreeSet<String>,
}

impl TargetFiles {
    pub fn preview() -> TargetFiles {
        TargetFiles {
            preview: true,
            ..TargetFiles::default()
        }
    }

    pub fn read(root: &str, session: Option<&str>) -> TargetFiles {
        let root = root.trim_end_matches('/');
        let read = |p: &str| {
            rot_sys::fsutil::read_capped(std::path::Path::new(&format!("{root}{p}")), 1 << 20).ok()
        };
        let session_exec = session.and_then(|s| {
            ["wayland-sessions", "xsessions"]
                .iter()
                .find_map(|d| read(&format!("/usr/share/{d}/{s}.desktop")))
                .and_then(|t| files::desktop_exec(&t))
        });
        TargetFiles {
            preview: false,
            session_exec,
            snapper_template: read("/usr/share/snapper/config-templates/default"),
            snapper_confd: read("/etc/conf.d/snapper"),
            grub_default: read("/etc/default/grub"),
            passwd: read("/etc/passwd"),
            installed: std::fs::read_dir(format!("{root}/var/lib/pacman/local"))
                .map(|rd| {
                    rd.flatten()
                        .filter_map(|e| e.file_name().into_string().ok())
                        .filter_map(|n| installed_name(&n))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

fn installed_name(dir: &str) -> Option<String> {
    let (rest, _release) = dir.rsplit_once('-')?;
    let (name, _version) = rest.rsplit_once('-')?;
    (!name.is_empty()).then(|| name.to_string())
}

pub fn check_user_free(tf: &TargetFiles, name: &str) -> Result<()> {
    let taken = tf.passwd.as_deref().is_some_and(|p| {
        p.lines()
            .any(|l| l.split(':').next().is_some_and(|n| n == name))
    });
    if taken {
        bail!(
            "The user name {name:?} is taken by a system account of the installed system; choose another name."
        );
    }
    Ok(())
}

pub fn rot_packages(catalog: &Catalog, cfg: &InstallConfig, sel: &Selection) -> BTreeSet<String> {
    cfg.groups(catalog)
        .iter()
        .filter_map(|g| catalog.group(g))
        .flat_map(|g| g.all_packages())
        .filter(|(p, s)| *s == Source::Rot && sel.repo.contains(*p))
        .map(|(p, _)| p.to_string())
        .collect()
}

pub fn rot_repo_unpublished(catalog: &Catalog) -> bool {
    catalog
        .repositories
        .iter()
        .find(|r| r.id == "rot")
        .is_some_and(|r| !r.published)
}

pub fn missing_rot_repo(catalog: &Catalog, cfg: &InstallConfig, sel: &Selection) -> Option<String> {
    let rot = rot_packages(catalog, cfg, sel);
    if rot.is_empty() || cfg.rot_repo.is_some() || !rot_repo_unpublished(catalog) {
        return None;
    }
    Some(format!(
        "{} come from the Rot repository, which is not published yet and was not found on this system. Pass --rot-repo <URL> (or set rot_repo in the configuration, or use the installation medium with /opt/rot/repo), or leave those packages out. Nothing was changed.",
        rot.iter().cloned().collect::<Vec<_>>().join(", ")
    ))
}

pub fn grub_luks_keymap_warning(plan: &Plan, keymap: &str) -> Option<String> {
    (plan.luks.is_some() && plan.boot == BootLocation::RootFs && keymap != "us").then(|| {
        format!(
            "GRUB asks for the disk passphrase with the US keyboard layout, not {keymap}. Use a passphrase of ASCII letters and digits and check that each key gives the same character on both layouts (y/z and punctuation often differ)."
        )
    })
}

pub fn grub_pbkdf2_warning(plan: &Plan) -> Option<String> {
    (plan.luks.is_some() && plan.boot == BootLocation::RootFs).then(|| {
        "Warning: GRUB must read the encrypted root, and it cannot use the Argon2id key derivation Rot normally gives a disk passphrase. This disk gets a PBKDF2 key slot (tuned to 5 seconds per guess), which is much cheaper for an attacker to brute-force. Use a long passphrase (five or more random words), or install with Rot's own EFI system partition so that /boot is outside the encrypted volume and systemd-boot is used.".into()
    })
}

pub struct Inputs<'a> {
    pub cfg: &'a InstallConfig,
    pub catalog: &'a Catalog,
    pub facts: &'a Facts,

    pub sel: &'a Selection,

    pub live_pacman_conf: &'a str,

    pub keyrings: &'a [String],
    pub rot_version: &'a str,

    pub created: &'a str,
}

struct Root<'a> {
    dir: &'a str,
}

impl Root<'_> {
    fn path(&self, p: &str) -> String {
        format!("{}{p}", self.dir)
    }

    fn cmd<I, S>(&self, label: impl Into<String>, program: &str, args: I) -> Step
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_string()).collect();
        if self.dir.is_empty() {
            Step::new(label, program, args, "")
        } else {
            let mut v = vec![self.dir.to_string(), program.to_string()];
            v.extend(args);
            Step::new(label, "arch-chroot", v, "")
        }
    }

    fn write(&self, p: &str, contents: &str, mode: u32) -> Step {
        write_file_step(&self.path(p), contents, mode)
    }

    fn note(&self, mut s: Step, consequence: &str) -> Step {
        let state = if self.dir.is_empty() {
            "The installed system keeps running".to_string()
        } else {
            format!(
                "The base system is installed in {} but not finished",
                self.dir
            )
        };
        let advice = if self.dir.is_empty() {
            format!(
                "Fix the cause shown above, then repeat this step as root (`{}`) and the steps after it. Every step can be repeated safely.",
                s.display()
            )
        } else {
            format!(
                "The installer unmounts {} when it stops. The receipt in it ({RECEIPT_PATH}) lists what Rot created: `rot-install --uninstall` removes those partitions, files and boot entries. Then fix the cause shown above and install again.",
                self.dir
            )
        };
        s.recovery = format!(
            "{state}: {consequence}. {advice} Every step of every phase, with file contents, is logged before the phase runs (`planned` lines in {LOG_PATH}); `rot-install --dry-run --config <file>` prints them too."
        );
        s
    }
}

pub struct Install<'a> {
    pub inputs: Inputs<'a>,
    pub plan: &'a Plan,
    pub platform: Platform,
    pub boot: Bootloader,

    pub packages: BTreeSet<String>,
    pub kernels: Vec<KernelImage>,
}

fn read_proc(path: &str) -> String {
    rot_sys::fsutil::read_capped(Path::new(path), 1 << 20).unwrap_or_default()
}

fn stop_gpg_agents(t: &str) -> Vec<Step> {
    [
        format!("{t}/etc/pacman.d/gnupg"),
        format!("{t}//etc/pacman.d/gnupg/"),
    ]
    .into_iter()
    .map(|gnupg| {
        Step::new(
            format!("Stop the key-management agent of {gnupg}"),
            "gpgconf",
            ["--homedir", gnupg.as_str(), "--kill", "all"],
            format!(
                "Harmless if it fails: the agent only keeps {t} busy; `gpgconf --homedir {gnupg} --kill all` stops it."
            ),
        )
    })
    .collect()
}

fn kernels(packages: &BTreeSet<String>) -> Vec<KernelImage> {
    KERNELS
        .iter()
        .filter(|k| packages.contains(**k))
        .filter_map(|k| KernelImage::for_package(k))
        .collect()
}

impl<'a> Install<'a> {
    pub fn new(inputs: Inputs<'a>, plan: &'a Plan) -> Result<Install<'a>> {
        let Some(platform) = Platform::from_id(&plan.platform) else {
            bail!("The plan names an unknown platform {:?}.", plan.platform);
        };
        let boot = match bootloader(plan) {
            Ok(b) => b,
            Err(e) => bail!("Rot cannot install a boot loader here: {e}."),
        };
        let mut packages = inputs.sel.repo.clone();
        packages.insert("mkinitcpio".into());
        packages.insert("plymouth".into());
        packages.insert(
            match plan.request.filesystem {
                Filesystem::Btrfs => "btrfs-progs",
                Filesystem::Ext4 => "e2fsprogs",
                Filesystem::Xfs => "xfsprogs",
            }
            .into(),
        );

        for v in plan.volumes.iter().filter(|v| v.format.is_some()) {
            let tool = match v.fstype.as_deref() {
                Some("vfat") => "dosfstools",
                Some("ext4" | "ext3" | "ext2") => "e2fsprogs",
                Some("btrfs") => "btrfs-progs",
                Some("xfs") => "xfsprogs",
                _ => continue,
            };
            packages.insert(tool.into());
        }
        if plan.luks.is_some() {
            packages.insert("cryptsetup".into());
        }
        if plan.request.swap == Swap::Zram {
            packages.insert("zram-generator".into());
        }
        if boot.is_grub() {
            packages.insert("grub".into());
        }
        if matches!(
            boot,
            Bootloader::SystemdBootShared
                | Bootloader::GrubEfi {
                    removable: false,
                    ..
                }
        ) {
            packages.insert("efibootmgr".into());
        }
        let security = inputs.cfg.security;
        if security.secure_boot {
            if boot != Bootloader::SystemdBoot {
                bail!(
                    "Secure Boot is set up only with systemd-boot on Rot's own EFI system partition; this installation uses another boot loader layout. Turn Secure Boot off in the installer or choose a layout where Rot owns the EFI system partition."
                );
            }
            packages.extend(secure::SECURE_BOOT_PACKAGES.map(String::from));
        }
        if security.tpm2_unlock {
            if plan.luks.is_none() {
                bail!("TPM unlock needs disk encryption.");
            }
            packages.extend(secure::TPM_PACKAGES.map(String::from));
        }
        let kernels = kernels(&packages);
        if kernels.is_empty() {
            bail!(
                "No kernel is selected. Keep the kernel group of this platform (kernel, kernel-arm64 or asahi), or add kernel-lts or kernel-zen."
            );
        }
        Ok(Install {
            inputs,
            plan,
            platform,
            boot,
            packages,
            kernels,
        })
    }

    fn root(&self) -> Root<'_> {
        Root {
            dir: &self.plan.request.target,
        }
    }

    fn repos(&self, rot_server: Option<&str>) -> String {
        let i = &self.inputs;
        pacman_conf_for(
            i.catalog,
            i.facts.platform_id(),
            i.live_pacman_conf,
            i.cfg.multilib,
            rot_server,
        )
    }

    pub fn target_pacman_conf(&self) -> String {
        self.repos(None)
    }

    pub fn preflight_steps(&self) -> Vec<Step> {
        let keyrings = self.inputs.keyrings;
        let untouched = "Nothing on the disks was changed.";
        let network = format!(
            "{untouched} Check the network (`ping archlinux.org`; Wi-Fi with `iwctl` or `nmtui`) and the mirrors in /etc/pacman.d/mirrorlist, then start the installation again."
        );
        let conf = self.repos(self.inputs.cfg.rot_repo.as_deref());
        let mut write = write_file_step(PACSTRAP_CONF, &conf, 0o644);
        write.label = "Write the pacman configuration for the installation".into();
        let mut v = vec![
            Step::new(
                "Wait until the clock is synchronised with a time server",
                "timeout",
                ["90", "/usr/lib/systemd/systemd-time-wait-sync"],
                format!(
                    "{untouched} Without the correct time, package signatures and certificates cannot be checked. Connect to the network, check `timedatectl` (NTP must be active and synchronised), then start the installation again."
                ),
            ),
            write,
            Step::new(
                "Prepare the package databases for the installation",
                "install",
                [
                    "-d",
                    "-m",
                    "0755",
                    &format!("{PREFLIGHT_DB}/local"),
                    &format!("{PREFLIGHT_DB}/sync"),
                    KEYRING_REFRESH_DB,
                ],
                untouched,
            ),
            Step::new(
                "Download the current package databases",
                "pacman",
                [
                    "--config",
                    PACSTRAP_CONF,
                    "--dbpath",
                    PREFLIGHT_DB,
                    "--logfile",
                    "/dev/null",
                    "-Sy",
                ],
                network.as_str(),
            ),
        ];
        if !keyrings.is_empty() {
            for (from, link) in [
                ("/var/lib/pacman/local".to_string(), "local"),
                (format!("{PREFLIGHT_DB}/sync"), "sync"),
            ] {
                v.push(Step::new(
                    format!("Link the {link} database for the key refresh"),
                    "ln",
                    [
                        "-sfn",
                        "--",
                        from.as_str(),
                        &format!("{KEYRING_REFRESH_DB}/{link}"),
                    ],
                    untouched,
                ));
            }
            let mut a = vec![
                "--config".to_string(),
                PACSTRAP_CONF.into(),
                "--dbpath".into(),
                KEYRING_REFRESH_DB.into(),
                "-S".into(),
                "--needed".into(),
                "--noconfirm".into(),
                "--".into(),
            ];
            a.extend(keyrings.iter().cloned());
            v.push(Step::new(
                "Update the package signing keys of the installation medium",
                "pacman",
                a,
                network.as_str(),
            ));
        }
        let mut a = vec![
            "--config".to_string(),
            PACSTRAP_CONF.into(),
            "--dbpath".into(),
            PREFLIGHT_DB.into(),
            "--logfile".into(),
            "/dev/null".into(),
            "-Sp".into(),
            "--noconfirm".into(),
            "--print-format".into(),
            "%n".into(),
            "--".into(),
        ];
        a.extend(self.packages.iter().cloned());
        v.push(Step::new(
            format!(
                "Check that {} packages and their dependencies are available",
                self.packages.len()
            ),
            "pacman",
            a,
            format!(
                "{untouched} A package or one of its dependencies is missing from the repositories: the mirrors may be out of date (pick current ones in /etc/pacman.d/mirrorlist) or a selected package was renamed; leave it out and start the installation again."
            ),
        ));
        v
    }

    pub fn pacstrap_steps(&self) -> Vec<Step> {
        let t = &self.plan.request.target;
        let mut args = vec![
            "-K".to_string(),
            "-C".into(),
            PACSTRAP_CONF.into(),
            t.clone(),
        ];
        args.extend(self.packages.iter().cloned());
        let mut pacstrap = Step::new(
            format!(
                "Install {} packages into {t} (pacstrap)",
                self.packages.len()
            ),
            "pacstrap",
            args,
            "",
        );
        pacstrap.recovery = format!(
            "The system at {t} is incomplete and the installer unmounts it when it stops. The packages are downloaded into {t}/var/cache/pacman/pkg, on the new root file system. Check the network (`ping archlinux.org`; Wi-Fi with `iwctl` or `nmtui`), the mirrors in /etc/pacman.d/mirrorlist and, if pacman reports a partition too full, the size of the root partition, then run the installer again. Every step is logged as a `planned` line in {LOG_PATH} (`rot-install --dry-run --config <file>` prints them too)."
        );

        let mut out = vec![pacstrap];
        out.extend(stop_gpg_agents(t));
        out
    }

    pub fn unwind_steps(&self) -> Vec<Step> {
        let t = self.plan.request.target.as_str();
        let mounts = read_proc("/proc/mounts");
        let mounted = mounts.lines().any(|l| {
            l.split_whitespace()
                .nth(1)
                .is_some_and(|m| m == t || m.strip_prefix(t).is_some_and(|r| r.starts_with('/')))
        });
        let mut v = Vec::new();
        if mounted {
            if let Some(sf) = &self.plan.swapfile {
                let path = format!("{t}{}", sf.path);
                if read_proc("/proc/swaps")
                    .lines()
                    .any(|l| l.split_whitespace().next() == Some(path.as_str()))
                {
                    v.push(Step::new(
                        format!("Turn off the swap file {path}"),
                        "swapoff",
                        [path.as_str()],
                        "",
                    ));
                }
            }
            v.extend(stop_gpg_agents(t));
            v.push(Step::new(
                format!("Unmount {t}"),
                "umount",
                ["-R", t],
                format!("Something under {t} is still in use; close it and run `umount -R {t}`."),
            ));
        }
        if let Some(l) = &self.plan.luks
            && Path::new("/dev/mapper").join(&l.mapper).exists()
        {
            v.push(Step::new(
                format!("Close the encrypted volume {}", l.mapper),
                "cryptsetup",
                ["close", l.mapper.as_str()],
                format!("Run `cryptsetup close {}` once nothing uses it.", l.mapper),
            ));
        }
        v
    }

    pub fn provisional_receipt(&self) -> Result<Receipt> {
        self.receipt(ReceiptState::Installing, self.planned_firmware()?)
    }

    pub fn receipt_step(&self, state: ReceiptState, fw: FirmwareBoot) -> Result<Step> {
        let r = self.root();
        let mut rs = r.write(RECEIPT_PATH, &self.receipt(state, fw)?.to_toml()?, 0o644);
        rs.label = match state {
            ReceiptState::Installing => {
                format!("Record the installation in progress in {RECEIPT_PATH}")
            }
            ReceiptState::Installed => format!("Write the installation receipt {RECEIPT_PATH}"),
        };
        Ok(r.note(
            rs,
            &format!(
                "the receipt that lets `rot-install --uninstall` and `rot` find Rot's partitions and boot files is missing; `rot-install --uninstall --receipt {PROVISIONAL_RECEIPT}` works until this computer restarts"
            ),
        ))
    }

    pub fn root_spec(&self) -> RootSpec {
        let p = self.plan;
        RootSpec {
            fs_uuid: p.root_format.uuid.clone(),
            fstype: p.root_format.fstype.clone(),
            luks_uuid: p.luks.as_ref().map(|l| l.uuid.clone()),
            subvol: p
                .subvolumes
                .iter()
                .find(|s| s.mountpoint == "/")
                .map(|s| s.name.clone()),
        }
    }

    pub fn cmdline(&self) -> String {
        let mut extra = vec!["quiet", "splash"];
        extra.extend(files::HARDENING);
        if self.platform == Platform::Pc {
            extra.push(files::HARDENING_X86);
        }
        files::kernel_cmdline(&self.root_spec(), &extra)
    }

    fn unified(&self) -> bool {
        self.inputs.cfg.security.secure_boot
    }

    fn rescue(&self) -> bool {
        self.plan.luks.is_some() && !self.inputs.cfg.security.tpm2_unlock
    }

    fn apply(&self, r: &Root, op: Op, v: &mut Vec<Step>) {
        v.push(match op {
            Op::Write {
                path,
                contents,
                mode,
            } => r.note(
                r.write(&path, &contents, mode),
                "Secure Boot is not completely set up",
            ),
            Op::Run { what, argv, secret } => {
                let Some((program, args)) = argv.split_first() else {
                    return;
                };
                let step = r.note(
                    r.cmd(what, program, args),
                    "Secure Boot or TPM unlock is not completely set up; `sudo rot secureboot` repeats the steps",
                );
                if secret { step.secret(LUKS_SECRET) } else { step }
            }
        });
    }

    fn nvidia(&self) -> bool {
        self.packages.iter().any(|p| {
            matches!(
                p.as_str(),
                "nvidia" | "nvidia-dkms" | "nvidia-open" | "nvidia-open-dkms"
            )
        })
    }

    pub fn configure_steps(&self, tf: &TargetFiles) -> Result<Vec<Step>> {
        let r = self.root();
        let cfg = self.inputs.cfg;
        let mut v = Vec::new();
        check_user_free(tf, &cfg.user.name)?;

        let mut fstab = r.write(
            "/etc/fstab",
            &files::fstab(&fstab_entries(self.plan)),
            0o644,
        );
        fstab.label = "Write /etc/fstab".into();
        v.push(r.note(fstab, "the new system cannot mount its file systems yet"));
        v.push(r.note(
            r.write("/etc/pacman.conf", &self.target_pacman_conf(), 0o644),
            "pacman in the new system may lack Rot's repositories",
        ));

        system_identity(&r, cfg, &self.packages, self.inputs.facts, &mut v);
        accounts(&r, cfg, &self.packages, &mut v);

        let cmdline = self.cmdline();
        v.push(r.note(
            r.write(
                "/etc/plymouth/plymouthd.conf",
                files::plymouthd_conf(),
                0o644,
            ),
            "the boot splash falls back to Plymouth's default theme",
        ));
        if self.unified() {
            for op in secure::key_ops(self.efi_arch()) {
                self.apply(&r, op, &mut v);
            }
            for op in secure::uki_ops(&self.kernels) {
                self.apply(&r, op, &mut v);
            }
        }
        v.push(r.note(
            r.write(
                "/etc/mkinitcpio.conf.d/rot.conf",
                &files::mkinitcpio_dropin(self.plan.luks.is_some(), self.nvidia()),
                0o644,
            ),
            "the initramfs configuration is incomplete",
        ));
        v.push(r.note(
            r.write(secure::KERNEL_CMDLINE, &format!("{cmdline}\n"), 0o644),
            "the kernel command line file is missing",
        ));
        if !self.unified() {
            for k in &self.kernels {
                v.push(r.note(
                    r.write(
                        &format!("/etc/mkinitcpio.d/{}.preset", k.preset()),
                        &files::mkinitcpio_preset(k, false),
                        0o644,
                    ),
                    "the fallback initramfs of this kernel is not built",
                ));
            }
        }
        v.push(r.note(
            r.cmd("Build the initramfs images", "mkinitcpio", ["-P"]),
            "the system cannot boot until the initramfs images are built",
        ));
        if self.unified() {
            for op in secure::sign_ops(&self.kernels) {
                self.apply(&r, op, &mut v);
            }
        }

        self.bootloader_steps(&r, &cmdline, tf, &mut v)?;
        if self.rescue() {
            for path in recovery::SULOGIN_DROPINS {
                v.push(r.note(
                    r.write(path, recovery::SULOGIN_DROPIN, 0o644),
                    "rescue mode asks for the root password, which is locked: start the installation medium to repair the system",
                ));
            }
        }
        if self.shares_esp() {
            v.push(r.note(
                r.cmd(
                    "Keep the random seed off the shared EFI system partition",
                    "systemctl",
                    ["mask", "systemd-boot-random-seed.service"],
                ),
                "systemd may refresh loader/random-seed on the shared EFI system partition (harmless to other systems)",
            ));
        }

        if self.plan.request.swap == Swap::Zram {
            v.push(r.note(
                r.write(
                    "/etc/systemd/zram-generator.conf",
                    files::zram_generator(),
                    0o644,
                ),
                "compressed swap is not configured",
            ));
        }
        services(
            &r,
            cfg,
            self.inputs.catalog,
            &self.packages,
            tf,
            Some(&self.boot),
            &mut v,
        );
        self.snapper(&r, tf, &mut v)?;
        if let (true, false, Some(l)) = (
            self.inputs.cfg.security.tpm2_unlock,
            self.unified(),
            &self.plan.luks,
        ) {
            self.apply(&r, secure::tpm_op(&l.device, false, true), &mut v);
        }

        Ok(v)
    }

    fn default_entry(&self) -> Result<String> {
        let k = self
            .kernels
            .first()
            .context("no kernel is selected to boot")?;
        Ok(if self.unified() {
            k.uki_name(false)
        } else {
            k.entry_name(false)
        })
    }

    fn boot_entries(&self) -> Vec<(&KernelImage, bool)> {
        self.kernels
            .iter()
            .flat_map(|k| [(k, false), (k, true)])
            .collect()
    }

    pub fn notes(&self, keymap: &str) -> Vec<String> {
        let mut v = Vec::new();
        if self.boot == Bootloader::SystemdBootShared {
            v.push(if self.plan.esp_loader_conf {
                "The shared EFI system partition had no loader.conf, so Rot created one (boot menu for 5 seconds, Rot's default entry); uninstalling Rot removes it. Rot's entries are on its boot partition.".into()
            } else {
                "The shared EFI system partition keeps its own loader.conf (systemd-boot reads it only from there): the default entry, the menu timeout and the boot menu editor follow it, not Rot's choices. Rot's entries are on its boot partition.".into()
            });
        }
        if self.shares_esp() && !self.plan.esp_loader_dir {
            v.push("systemd-boot itself writes loader/random-seed on the shared EFI system partition at every boot (no loader.conf option prevents it); the file is harmless to other systems and stays after Rot is removed, because the loader directory was already there.".into());
        }
        v.push(if self.rescue() {
            "Rescue mode: the boot menu offers a root shell for repairs; it is reached only after the disk passphrase.".into()
        } else {
            "Rescue mode is not offered, because nothing but the boot menu would stand between anyone at the keyboard and a root shell (root is locked and the disk is not protected by a passphrase at boot). To repair the system, start the Rot installation medium.".into()
        });
        v.extend(grub_luks_keymap_warning(self.plan, keymap));
        v.extend(grub_pbkdf2_warning(self.plan));
        v.extend(self.secure_notes());
        for g in &self.inputs.cfg.remove_groups {
            let removed = self.inputs.catalog.group(g);
            if let Some(w) = removed.and_then(|g| g.removal_warning.as_deref()) {
                v.push(format!(
                    "Warning: {} is left out. {w}",
                    removed.map_or(g.as_str(), |g| g.name.as_str())
                ));
            }
        }
        v
    }

    fn secure_notes(&self) -> Vec<String> {
        let security = self.inputs.cfg.security;
        let firmware = self.inputs.facts.firmware;
        let mut v = Vec::new();
        if security.secure_boot {
            v.push("Secure Boot: Rot creates its own keys with sbctl, enrolls them together with Microsoft's, signs systemd-boot and builds signed unified kernel images (no boot menu editing, the kernel command line is part of the signed image). Keep /var/lib/sbctl safe; it holds the signing keys.".into());
        } else if firmware.uefi && self.boot == Bootloader::SystemdBoot {
            v.push(if firmware.setup_mode {
                "Secure Boot is not set up. To turn it on later, run `sudo rot secureboot enable`.".to_string()
            } else {
                "Secure Boot is not set up because the firmware is not in setup mode. To turn it on later, clear the Secure Boot keys in the firmware settings (this puts it in setup mode), start Rot and run `sudo rot secureboot enable`.".to_string()
            });
        }
        if security.tpm2_unlock {
            v.push(if security.secure_boot {
                "TPM unlock: it is bound to the Secure Boot state, which only exists after the first boot. After the first boot run `sudo rot encryption tpm` and enter the disk passphrase once; until then the passphrase is asked at every boot. The passphrase always keeps working.".to_string()
            } else {
                "TPM unlock: the disk unlocks automatically while the firmware, its Secure Boot keys and settings stay unchanged (TPM PCR 7); after such a change the passphrase is asked, and `sudo rot encryption tpm` binds the TPM again.".to_string()
            });
        }
        v
    }

    fn shares_esp(&self) -> bool {
        self.plan.firmware == Firmware::Uefi
            && self.plan.volume(Role::Esp).is_some_and(|e| !e.created)
            && self.plan.boot != BootLocation::Esp
    }

    fn efi_arch(&self) -> &'static str {
        EfiArch::of(self.platform).suffix()
    }

    fn bootloader_steps(
        &self,
        r: &Root,
        cmdline: &str,
        tf: &TargetFiles,
        v: &mut Vec<Step>,
    ) -> Result<()> {
        let unbootable = "the system is not bootable yet";
        match &self.boot {
            Bootloader::SystemdBoot | Bootloader::SystemdBootShared => {
                if self.boot == Bootloader::SystemdBoot {
                    v.push(r.note(
                        r.cmd(
                            "Install systemd-boot on the EFI system partition",
                            "bootctl",
                            ["install", "--esp-path=/boot", "--no-variables"],
                        ),
                        unbootable,
                    ));
                    let default = self.default_entry()?;
                    v.push(r.note(
                        r.write(
                            "/boot/loader/loader.conf",
                            &files::loader_conf(&default),
                            0o644,
                        ),
                        unbootable,
                    ));
                } else {
                    let file = format!("systemd-boot{}.efi", self.efi_arch());
                    let src = r.path(&format!("/usr/lib/systemd/boot/efi/{file}"));
                    let dst = r.path(&format!("/efi/EFI/rot/{file}"));
                    let (_, _, esp) = self.esp_location()?;
                    v.push(r.note(
                        Step::new(
                            format!("Copy systemd-boot to EFI/rot/{file} on the shared EFI system partition"),
                            "install",
                            ["-D", "-m", "0644", &src, &dst],
                            "",
                        )
                        .check(esp),
                        unbootable,
                    ));
                    for l in self
                        .plan
                        .chainload
                        .iter()
                        .filter(|l| !l.dir.eq_ignore_ascii_case("Microsoft"))
                    {
                        v.push(r.note(
                            r.write(
                                &format!("/efi/{}", chain_entry_path(l)),
                                &files::chain_entry(l),
                                0o644,
                            ),
                            "the boot menu lacks an entry for this system; it still starts from the firmware's boot menu",
                        ));
                    }
                    if self.plan.esp_loader_conf {
                        let default = self.default_entry()?;
                        v.push(r.note(
                            r.write(
                                "/efi/loader/loader.conf",
                                &files::shared_loader_conf(&default),
                                0o644,
                            ),
                            "the boot menu is hidden; hold Space while starting to show it",
                        ));
                    }
                }
                if !self.unified() {
                    for (k, fallback) in self.boot_entries() {
                        let title = format!(
                            "Rot ({}){}",
                            k.package,
                            if fallback {
                                " (fallback initramfs)"
                            } else {
                                ""
                            }
                        );
                        v.push(r.note(
                            r.write(
                                &format!("{ENTRIES}/{}", k.entry_name(fallback)),
                                &k.loader_entry(&title, "", fallback, cmdline),
                                0o644,
                            ),
                            "the boot menu lacks this entry",
                        ));
                    }
                    if let (true, Some(k)) = (self.rescue(), self.kernels.first()) {
                        v.push(r.note(
                            r.write(
                                &format!("{ENTRIES}/{}", recovery::RESCUE_ENTRY),
                                &recovery::rescue_entry(k, cmdline),
                                0o644,
                            ),
                            "the boot menu has no rescue mode entry",
                        ));
                    }
                }
            }
            Bootloader::GrubEfi { .. } | Bootloader::GrubBios { .. } => {
                let template = match (&tf.grub_default, tf.preview) {
                    (Some(t), _) => t.clone(),
                    (None, true) => String::new(),
                    (None, false) => bail!(
                        "{} is missing after pacstrap; the grub package did not install",
                        r.path("/etc/default/grub")
                    ),
                };
                let gc = files::grub_cmdline(cmdline);
                let mut vars = vec![
                    ("GRUB_CMDLINE_LINUX", gc.as_str()),
                    (
                        "GRUB_DISABLE_RECOVERY",
                        if self.rescue() { "false" } else { "true" },
                    ),
                ];

                if self.plan.luks.is_some() && self.plan.boot == BootLocation::RootFs {
                    vars.push(("GRUB_ENABLE_CRYPTODISK", "y"));
                }
                v.push(r.note(
                    r.write(
                        "/etc/default/grub",
                        &files::set_shell_vars(&template, &vars),
                        0o644,
                    ),
                    unbootable,
                ));
                let install = match &self.boot {
                    Bootloader::GrubEfi {
                        target,
                        efi_dir,
                        removable,
                    } => {
                        let mut a = vec![
                            format!("--target={target}"),
                            format!("--efi-directory={efi_dir}"),
                            "--boot-directory=/boot".into(),
                        ];
                        a.push("--no-nvram".into());
                        if *removable {
                            a.push("--removable".into());
                        } else {
                            a.push("--bootloader-id=rot".into());
                        }
                        r.cmd("Install GRUB (UEFI)", "grub-install", a)
                    }
                    Bootloader::GrubBios { disk } => {
                        let check = self
                            .plan
                            .table
                            .as_ref()
                            .map(|t| t.check.clone().without_ptuuid());
                        let mut s = r.cmd(
                            format!("Install GRUB into the BIOS boot partition of {disk}"),
                            "grub-install",
                            ["--target=i386-pc", disk.as_str()],
                        );
                        if let Some(c) = check {
                            s = s.check(DeviceCheck::Disk(c));
                        }
                        s
                    }
                    _ => bail!("{:?} is not a GRUB boot loader", self.boot),
                };
                v.push(r.note(install, unbootable));
                if let (Some(uuid), false) = (
                    self.plan.volume(Role::Esp).and_then(|e| e.fs_id.as_deref()),
                    self.plan.chainload.is_empty(),
                ) {
                    v.push(r.note(
                        r.write(
                            "/boot/grub/custom.cfg",
                            &files::grub_chainload(&self.plan.chainload, uuid),
                            0o644,
                        ),
                        "the GRUB menu lacks entries for the other systems; they still start from the firmware's boot menu",
                    ));
                }
                v.push(r.note(
                    r.cmd(
                        "Write the GRUB menu",
                        "grub-mkconfig",
                        ["-o", "/boot/grub/grub.cfg"],
                    ),
                    unbootable,
                ));
            }
        }
        Ok(())
    }

    fn esp_location(&self) -> Result<(String, u32, DeviceCheck)> {
        let esp = self
            .plan
            .volume(Role::Esp)
            .context("the plan has no EFI system partition")?;
        match &esp.check {
            Some(c) => Ok((
                c.disk.path.clone(),
                c.partn,
                DeviceCheck::Partition(c.clone()),
            )),
            None => self
                .plan
                .created_check(&esp.device)
                .map(|c| (c.disk.path.clone(), c.partn, DeviceCheck::Created(c)))
                .context("the EFI system partition has no identity check"),
        }
    }

    fn firmware_loader(&self) -> Option<(String, &'static str)> {
        let arch = self.efi_arch();
        match &self.boot {
            Bootloader::SystemdBoot => {
                Some((format!("EFI/systemd/systemd-boot{arch}.efi"), "/boot"))
            }
            Bootloader::SystemdBootShared => {
                Some((format!("EFI/rot/systemd-boot{arch}.efi"), "/efi"))
            }
            Bootloader::GrubEfi {
                removable: false,
                efi_dir,
                ..
            } => Some((format!("EFI/rot/grub{arch}.efi"), efi_dir)),
            _ => None,
        }
    }

    fn fallback_path(&self) -> String {
        format!("EFI/BOOT/BOOT{}.EFI", self.efi_arch().to_ascii_uppercase())
    }

    fn fallback_possible(&self) -> bool {
        self.plan.esp_fallback_free && self.boot != Bootloader::SystemdBoot
    }

    pub fn firmware_steps(&self) -> Result<Vec<Step>> {
        let Some((file, _)) = self.firmware_loader() else {
            return Ok(Vec::new());
        };
        let (disk, partn, check) = self.esp_location()?;
        let loader = format!("\\{}", file.replace('/', "\\"));
        Ok(vec![
            Step::new(
                format!("Add the firmware boot entry \"{ESP_LABEL_ROT}\""),
                "efibootmgr",
                [
                    "--create",
                    "--disk",
                    disk.as_str(),
                    "--part",
                    &partn.to_string(),
                    "--label",
                    ESP_LABEL_ROT,
                    "--loader",
                    &loader,
                ],
                "The system is installed; only the firmware boot entry is missing.",
            )
            .check(check),
        ])
    }

    pub fn fallback_steps(&self) -> Result<Vec<Step>> {
        let (Some((file, mount)), true) = (self.firmware_loader(), self.fallback_possible()) else {
            return Ok(Vec::new());
        };
        let (_, _, check) = self.esp_location()?;
        let r = self.root();
        let fallback = self.fallback_path();
        Ok(vec![
            Step::new(
                format!("Install Rot's boot loader as the firmware's fallback loader {fallback}"),
                "install",
                [
                    "-D",
                    "-m",
                    "0644",
                    &r.path(&format!("{mount}/{file}")),
                    &r.path(&format!("{mount}/{fallback}")),
                ],
                format!("The system is installed but has no firmware boot entry; choose {file} in the firmware's boot menu to start it."),
            )
            .check(check),
        ])
    }

    pub fn planned_firmware(&self) -> Result<FirmwareBoot> {
        Ok(FirmwareBoot {
            entry: !self.firmware_steps()?.is_empty(),
            fallback: !self.fallback_steps()?.is_empty(),
        })
    }

    pub fn firmware_note(&self, error: &str, fallback_used: bool) -> String {
        let how = if fallback_used {
            format!(
                "Rot's boot loader was installed as the firmware's fallback loader ({}), which the firmware starts from that disk when no entry works; choose the disk in the firmware's boot menu if another system starts instead.",
                self.fallback_path()
            )
        } else if self.boot == Bootloader::SystemdBoot {
            "Rot's own EFI system partition has the firmware's fallback loader, which starts Rot: choose the disk in the firmware's boot menu.".to_string()
        } else {
            let file = self.firmware_loader().map(|(f, _)| f).unwrap_or_default();
            format!(
                "The fallback loader path belongs to another system, so it was left alone: choose {file} with the firmware's \"boot from file\" option to start Rot."
            )
        };
        format!(
            "The firmware did not accept a boot entry for Rot ({error}). {how} Once Rot runs, `sudo efibootmgr` can add the entry."
        )
    }

    fn snapper(&self, r: &Root, tf: &TargetFiles, v: &mut Vec<Step>) -> Result<()> {
        let wanted = self.plan.request.filesystem == Filesystem::Btrfs
            && self
                .plan
                .subvolumes
                .iter()
                .any(|s| s.mountpoint == "/.snapshots")
            && self.packages.contains("snapper");
        if !wanted {
            return Ok(());
        }
        let template = match (&tf.snapper_template, tf.preview) {
            (Some(t), _) => t.clone(),
            (None, true) => String::new(),
            (None, false) => bail!(
                "{} is missing after pacstrap; the snapper package did not install",
                r.path("/usr/share/snapper/config-templates/default")
            ),
        };
        let off = "snapshots are not configured (the system works without them)";
        v.push(r.note(
            r.write(
                "/etc/snapper/configs/root",
                &files::set_shell_vars(&template, files::SNAPPER_ROOT),
                0o640,
            ),
            off,
        ));
        let confd = tf.snapper_confd.clone().unwrap_or_default();
        v.push(r.note(
            r.write(
                "/etc/conf.d/snapper",
                &files::set_shell_vars(&confd, &[("SNAPPER_CONFIGS", "root")]),
                0o644,
            ),
            off,
        ));
        v.push(r.note(
            r.cmd(
                "Restrict /.snapshots to root",
                "chmod",
                ["750", "/.snapshots"],
            ),
            off,
        ));
        v.push(r.note(
            r.cmd(
                "Enable snapper-cleanup.timer",
                "systemctl",
                ["enable", "snapper-cleanup.timer"],
            ),
            "old snapshots are not cleaned up automatically",
        ));
        Ok(())
    }

    pub fn receipt(&self, state: ReceiptState, fw: FirmwareBoot) -> Result<Receipt> {
        let i = &self.inputs;
        let mut rc = Receipt::from_plan(self.plan, state, i.rot_version, i.created);
        let mut entries: Vec<String> = self
            .boot_entries()
            .into_iter()
            .map(|(k, fb)| {
                if self.unified() {
                    k.uki_name(fb)
                } else {
                    k.entry_name(fb)
                }
            })
            .collect();
        if self.rescue() && !self.unified() && !self.boot.is_grub() {
            entries.push(recovery::RESCUE_ENTRY.into());
        }
        let mut esp_paths = Vec::new();
        match &self.boot {
            Bootloader::SystemdBoot => {
                rc.boot_entries = entries
                    .iter()
                    .map(|e| format!("systemd-boot:{e}"))
                    .collect();
                if !self.unified() {
                    esp_paths.extend(entries.iter().map(|e| format!("loader/entries/{e}")));
                    esp_paths.push(format!("loader/entries/{}", recovery::KNOWN_GOOD_ENTRY));
                    esp_paths.push(RECOVERY_DIR.into());
                }
            }
            Bootloader::SystemdBootShared => {
                rc.boot_entries = entries
                    .iter()
                    .map(|e| format!("systemd-boot:{e}"))
                    .collect();
                esp_paths.push(format!("EFI/rot/systemd-boot{}.efi", self.efi_arch()));
                esp_paths.extend(
                    self.plan
                        .chainload
                        .iter()
                        .filter(|l| !l.dir.eq_ignore_ascii_case("Microsoft"))
                        .map(chain_entry_path),
                );
                if self.plan.esp_loader_conf {
                    esp_paths.push("loader/loader.conf".into());
                }
                if self.plan.esp_loader_dir {
                    esp_paths.push("loader/random-seed".into());
                }
            }
            Bootloader::GrubEfi {
                removable: false, ..
            } => {
                rc.boot_entries = vec!["grub:/boot/grub/grub.cfg".into()];
                esp_paths.push(format!("EFI/rot/grub{}.efi", self.efi_arch()));
            }

            Bootloader::GrubEfi { .. } | Bootloader::GrubBios { .. } => {
                rc.boot_entries = vec!["grub:/boot/grub/grub.cfg".into()];
            }
        }
        if fw.entry {
            rc.boot_entries
                .push(format!("{EFI_ENTRY_PREFIX}{ESP_LABEL_ROT}"));
        }
        if fw.fallback {
            esp_paths.push(self.fallback_path());
        }
        if let Some(esp) = rc.esp.as_mut() {
            esp.paths_written = esp_paths;
        }
        rc.packages = self.packages.iter().cloned().collect();
        rc.validate()?;
        Ok(rc)
    }
}

fn chain_entry_path(l: &rot_storage::inspect::Loader) -> String {
    let slug: String = l
        .dir
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("loader/entries/rot-chain-{slug}.conf")
}

pub fn pacman_conf_for(
    catalog: &Catalog,
    platform: &str,
    live_pacman_conf: &str,
    multilib: bool,
    rot_server: Option<&str>,
) -> String {
    let mut repos: Vec<Repository> = catalog
        .repositories_for(platform)
        .into_iter()
        .cloned()
        .collect();
    if let Some(server) = rot_server {
        repos.retain(|r| r.id != "rot");
        if let Some(mut rot) = catalog.repositories.iter().find(|r| r.id == "rot").cloned() {
            rot.servers = vec![server.to_string()];
            rot.published = true;
            repos.push(rot);
        }
    }
    let local = rot_server.is_some_and(|s| s.starts_with("file://"));
    let refs: Vec<ConfRepo> = repos
        .iter()
        .map(|repo| ConfRepo {
            repo,
            sig_level: (local && repo.id == "rot").then_some(files::LOCAL_SIG_LEVEL),
        })
        .collect();
    files::pacman_conf(live_pacman_conf, &refs, multilib)
}

pub fn fstab_entries(plan: &Plan) -> Vec<FsEntry> {
    let t = plan.request.target.as_str();
    let mut out = Vec::new();
    for m in &plan.mounts {
        let target = match m.target.strip_prefix(t) {
            Some("") => "/".to_string(),
            Some(rest) => rest.to_string(),
            None => m.target.clone(),
        };
        let spec = if m.source == plan.root_device {
            format!("UUID={}", plan.root_format.uuid)
        } else {
            plan.volumes
                .iter()
                .find(|v| v.device == m.source)
                .and_then(|v| v.fs_id.clone())
                .map_or_else(|| m.source.clone(), |u| format!("UUID={u}"))
        };
        let pass = match (m.fstype.as_str(), target == "/") {
            ("btrfs" | "xfs", _) => 0,
            (_, true) => 1,
            _ => 2,
        };
        out.push(FsEntry {
            spec,
            target,
            fstype: m.fstype.clone(),
            options: if m.options.is_empty() {
                "defaults".into()
            } else {
                m.options.join(",")
            },
            pass,
        });
    }
    if let Some(sf) = &plan.swapfile {
        out.push(FsEntry {
            spec: sf.path.clone(),
            target: "none".into(),
            fstype: "swap".into(),
            options: "defaults".into(),
            pass: 0,
        });
    }
    out
}

fn system_identity(
    r: &Root,
    cfg: &InstallConfig,
    packages: &BTreeSet<String>,
    facts: &Facts,
    v: &mut Vec<Step>,
) {
    let platform = facts.platform;
    let locales: Vec<(&str, &str)> = std::iter::once(cfg.locale.as_str())
        .chain(cfg.extra_locales.iter().map(String::as_str))
        .map(|l| {
            let charset = facts
                .charsets
                .get(l)
                .map_or_else(|| files::guess_charset(l), String::as_str);
            (l, charset)
        })
        .collect();
    let lang = "programs fall back to the C locale";
    v.push(r.note(
        r.write("/etc/locale.gen", &files::locale_gen(&locales), 0o644),
        lang,
    ));
    v.push(r.note(
        r.cmd("Generate the locales", "locale-gen", Vec::<&str>::new()),
        lang,
    ));
    v.push(r.note(
        r.write("/etc/locale.conf", &files::locale_conf(&cfg.locale), 0o644),
        lang,
    ));
    v.push(r.note(
        r.write(
            "/etc/vconsole.conf",
            &files::vconsole(&cfg.keymap, packages.contains("terminus-font")),
            0o644,
        ),
        "the console uses the US keyboard layout",
    ));
    v.push(r.note(
        r.write("/etc/hostname", &files::hostname(&cfg.hostname), 0o644),
        "the system has no host name",
    ));
    let zone = format!("/usr/share/zoneinfo/{}", cfg.timezone);
    v.push(r.note(
        r.cmd(
            format!("Set the time zone {}", cfg.timezone),
            "ln",
            ["-sf", zone.as_str(), "/etc/localtime"],
        ),
        "the clock shows UTC",
    ));
    if platform == Some(Platform::Pc) {
        v.push(r.note(
            r.cmd(
                "Set the hardware clock from the system clock (UTC)",
                "hwclock",
                ["--systohc"],
            ),
            "the hardware clock may be off until time synchronization runs",
        ));
    }
}

fn accounts(r: &Root, cfg: &InstallConfig, packages: &BTreeSet<String>, v: &mut Vec<Step>) {
    let u = &cfg.user;
    let mut groups: Vec<&str> = Vec::new();
    if u.admin {
        groups.push("wheel");
    }
    if packages.contains("libvirt") {
        groups.push("libvirt");
    }
    let groups = groups.join(",");
    let mut args: Vec<&str> = vec!["-m"];
    if !groups.is_empty() {
        args.extend(["-G", groups.as_str()]);
    }
    if !u.full_name.is_empty() {
        args.extend(["-c", u.full_name.as_str()]);
    }
    args.push(u.name.as_str());
    let nologin = "nobody can log in yet";
    let mut useradd = r.note(
        r.cmd(format!("Create the user {}", u.name), "useradd", args),
        nologin,
    );

    let userdel = if r.dir.is_empty() {
        format!("userdel -r {}", u.name)
    } else {
        format!("arch-chroot {} userdel -r {}", r.dir, u.name)
    };
    useradd.recovery = useradd.recovery.replace(
        "Every step can be repeated safely.",
        &format!(
            "If useradd reports that {0} or its home directory exists, a previous attempt got that far: remove it with `{userdel}` first, then repeat. If the name belongs to a system account, choose another name.",
            u.name
        ),
    );
    v.push(useradd);
    v.push(
        r.note(
            r.cmd(
                format!("Set the password of {}", u.name),
                "chpasswd",
                Vec::<&str>::new(),
            )
            .secret(USER_SECRET),
            &format!("{} has no password and cannot log in", u.name),
        ),
    );
    if u.admin {
        v.push(r.note(
            r.cmd("Lock the root account (use sudo)", "passwd", ["-l", "root"]),
            "root has no password set (and so cannot log in)",
        ));
        let mut w = r.write("/etc/sudoers.d/10-rot-wheel", files::sudoers_wheel(), 0o440);
        w.label = "Allow members of wheel to use sudo".into();
        v.push(r.note(w, "sudo does not work and root is locked; set a root password with `arch-chroot /mnt passwd`"));
        v.push(r.note(
            r.cmd(
                "Check the sudo rule",
                "visudo",
                ["-cf", "/etc/sudoers.d/10-rot-wheel"],
            ),
            "the sudo rule may be invalid; remove /etc/sudoers.d/10-rot-wheel if visudo reports an error",
        ));
    } else {
        v.push(
            r.note(
                r.cmd("Set the root password", "chpasswd", Vec::<&str>::new())
                    .secret(ROOT_SECRET),
                "root has no password",
            ),
        );
    }
}

fn services(
    r: &Root,
    cfg: &InstallConfig,
    catalog: &Catalog,
    packages: &BTreeSet<String>,
    tf: &TargetFiles,
    boot: Option<&Bootloader>,
    v: &mut Vec<Step>,
) {
    let has = |p: &str| packages.contains(p);
    let mut units: Vec<&str> = Vec::new();
    if boot == Some(&Bootloader::SystemdBoot) {
        units.push("systemd-boot-update.service");
    }
    if has("networkmanager") {
        units.push("NetworkManager.service");
    }
    units.extend(["systemd-timesyncd.service", "fstrim.timer"]);
    if has("bluez") {
        units.push("bluetooth.service");
    }
    if has("apparmor") {
        units.push("apparmor.service");
    }
    if has("cups") {
        units.push("cups.socket");
    }
    let desktop = cfg.desktop(catalog).and_then(|d| catalog.desktop(d));
    if let Some(d) = desktop {
        if d.login == "greetd" && has("greetd") {
            let exec = tf.session_exec.clone().unwrap_or_else(|| d.session.clone());
            let greeter = if has(greeter::GREETER) && has(greeter::COMPOSITOR) {
                Greeter::rot(Some(&exec))
            } else {
                Greeter::tuigreet(Some(&exec))
            };
            v.push(r.note(
                r.write(
                    "/etc/greetd/config.toml",
                    &files::greetd_config(&greeter, has("rot-greeter").then_some("rot-greeter")),
                    0o644,
                ),
                "the graphical login is not configured; log in on the console and start the session by hand",
            ));
            units.push("greetd.service");
        } else if has(&d.login) {
            units.push(match d.login.as_str() {
                "lightdm" => "lightdm.service",
                "sddm" => "sddm.service",
                "gdm" => "gdm.service",
                _ => "",
            });
        }
    }
    if cfg.update_check && has("rot-cli") {
        units.push("rot-update-check.timer");
    }
    for u in units.into_iter().filter(|u| !u.is_empty()) {
        v.push(r.note(
            r.cmd(format!("Enable {u}"), "systemctl", ["enable", u]),
            &format!("{u} does not start automatically (`systemctl enable --now {u}` later)"),
        ));
    }
}

pub fn firstboot_packages(inputs: &Inputs, tf: &TargetFiles) -> (Vec<String>, Vec<String>) {
    let rot = if rot_repo_unpublished(inputs.catalog) {
        rot_packages(inputs.catalog, inputs.cfg, inputs.sel)
    } else {
        BTreeSet::new()
    };
    let install = inputs
        .sel
        .repo
        .iter()
        .filter(|p| !tf.installed.contains(*p) && !rot.contains(*p))
        .cloned()
        .collect();
    let left_out = inputs
        .sel
        .repo
        .iter()
        .filter(|p| rot.contains(*p))
        .cloned()
        .collect();
    (install, left_out)
}

pub fn firstboot_steps(inputs: &Inputs, tf: &TargetFiles) -> Vec<Step> {
    let r = Root { dir: "" };
    let cfg = inputs.cfg;
    let packages: BTreeSet<String> = inputs.sel.repo.clone();
    let (install, _) = firstboot_packages(inputs, tf);
    let mut v = Vec::new();
    let mut args = vec!["-Syu", "--needed", "--noconfirm"];
    args.extend(install.iter().map(String::as_str));
    v.push(r.note(
        Step::new(
            format!("Update the system and install {} selected packages", install.len()),
            "pacman",
            args,
            "",
        ),
        "the system is not updated and the selected packages are not installed; check the network (`nmtui`) and repeat",
    ));
    system_identity(&r, cfg, &packages, inputs.facts, &mut v);
    accounts(&r, cfg, &packages, &mut v);
    if packages.contains("zram-generator") {
        v.push(r.note(
            r.write(
                "/etc/systemd/zram-generator.conf",
                files::zram_generator(),
                0o644,
            ),
            "compressed swap is not configured",
        ));
    }
    services(&r, cfg, inputs.catalog, &packages, tf, None, &mut v);
    v
}
