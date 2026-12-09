//! The installation after storage: pacstrap, system configuration, boot
//! loader, services and the receipt, as ordered [`Step`]s for
//! [`rot_storage::run_steps`]. Pure except [`TargetFiles::read`].
//!
//! Two phases, because some files are read from the target once pacstrap
//! has installed them ([`TargetFiles`]: the desktop session's `Exec=`,
//! snapper's template, `/etc/default/grub`):
//!
//! 1. [`Install::pacstrap_steps`]: write the pacstrap pacman.conf on the
//!    live system, `pacstrap -K -C … /mnt <packages>`.
//! 2. [`Install::configure_steps`]: fstab, pacman.conf, locale, keyboard,
//!    host name, time zone, user, sudo, initramfs, boot loader, services,
//!    snapper, receipt (always last).
//!
//! Boot loader by platform, firmware and [`BootLocation`]:
//!
//! | platform | firmware | kernels | loader |
//! |---|---|---|---|
//! | pc, arm64 | UEFI | Rot's own ESP at /boot | systemd-boot (`bootctl install`) |
//! | pc, arm64 | UEFI | XBOOTLDR at /boot, shared ESP at /efi | systemd-boot copied to `EFI/rot/` + an EFI boot entry; nothing else on the shared ESP |
//! | pc, arm64 | UEFI | root file system (reused ESP at /efi) | GRUB `--bootloader-id=rot` (`EFI/rot/`) |
//! | pc | BIOS | ext4 /boot | GRUB i386-pc on the disk |
//! | apple-silicon | (U-Boot) | the Asahi ESP at /boot | GRUB `--removable` (`EFI/BOOT/BOOTAA64.EFI`, what U-Boot starts; the asahi-alarm convention) |
//! | apple-silicon | | root file system | refused: U-Boot only starts the removable path, which another system's loader holds |
//!
//! `--firstboot` ([`firstboot_steps`]) runs on an installed system (the
//! Apple Silicon image from the Asahi installer): packages, locale,
//! keyboard, host name, time zone, user, sudo, zram and services. Storage,
//! pacstrap, fstab, pacman.conf, initramfs, boot loader, snapper and the
//! receipt belong to the image.

use std::collections::BTreeSet;

use anyhow::{Result, bail};
use rot_core::catalog::{Catalog, Repository, Selection};
use rot_storage::plan::{BootLocation, Plan, Role};
use rot_storage::receipt::RECEIPT_PATH;
use rot_storage::{DeviceCheck, Filesystem, Firmware, Receipt, Step, Swap, write_file_step};

use crate::config::{Facts, InstallConfig};
use crate::files::{self, FsEntry, Kernel, RootSpec};

/// Secret `name:password` for the first user (stdin of `chpasswd`).
pub const USER_SECRET: &str = "user";
/// Secret `root:password` when the first user is not an administrator.
pub const ROOT_SECRET: &str = "root";
/// The pacman.conf pacstrap uses, on the live system.
pub const PACSTRAP_CONF: &str = "/run/rot-install/pacman.conf";
/// The installer's JSON-lines log, copied into the target at the end.
pub const LOG_PATH: &str = "/var/log/rot-install.log";
/// Kernel packages in boot-menu order (the first installed one is the default).
const KERNELS: &[&str] = &[
    "linux",
    "linux-aarch64",
    "linux-asahi",
    "linux-zen",
    "linux-lts",
    "linux-hardened",
];

/// The chosen boot loader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bootloader {
    /// `bootctl install` on the ESP Rot owns, mounted at /boot.
    SystemdBoot,
    /// systemd-boot copied to `EFI/rot/` on a shared ESP (/efi) with an EFI
    /// boot entry; entries on Rot's XBOOTLDR partition (/boot).
    SystemdBootShared,
    /// GRUB for UEFI. `removable`: `EFI/BOOT/BOOT*.EFI`, no NVRAM entry.
    GrubEfi {
        target: &'static str,
        efi_dir: &'static str,
        removable: bool,
    },
    /// GRUB in the BIOS boot partition of `disk`.
    GrubBios { disk: String },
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

/// The boot loader a plan needs, or why this combination is not supported.
pub fn bootloader(plan: &Plan) -> Result<Bootloader, String> {
    let p = plan.platform.as_str();
    let efi_target = if p == "pc" { "x86_64-efi" } else { "arm64-efi" };
    match (p, plan.firmware, plan.boot) {
        ("pc", Firmware::Bios, BootLocation::BootPartition) => match &plan.table {
            Some(t) => Ok(Bootloader::GrubBios {
                disk: t.disk.clone(),
            }),
            None => Err("legacy BIOS needs the disk Rot partitions".into()),
        },
        ("pc" | "arm64", Firmware::Uefi, BootLocation::Esp) => Ok(Bootloader::SystemdBoot),
        ("pc" | "arm64", Firmware::Uefi, BootLocation::Xbootldr) => {
            Ok(Bootloader::SystemdBootShared)
        }
        ("pc" | "arm64", Firmware::Uefi, BootLocation::RootFs) => Ok(Bootloader::GrubEfi {
            target: efi_target,
            efi_dir: "/efi",
            removable: false,
        }),
        ("apple-silicon", _, BootLocation::Esp) => Ok(Bootloader::GrubEfi {
            target: "arm64-efi",
            efi_dir: "/boot",
            removable: true,
        }),
        ("apple-silicon", _, BootLocation::RootFs) => Err(
            "the Asahi EFI system partition already holds another system's boot loader. U-Boot on Apple Silicon starts only EFI/BOOT/BOOTAA64.EFI, which Rot will not replace; run the Asahi installer again and create a separate UEFI environment for Rot".into(),
        ),
        (p, f, b) => Err(format!(
            "no supported boot loader for {p} with {} firmware and kernels in {b:?}",
            f.id()
        )),
    }
}

/// Files read from the target after pacstrap. `None`: not installed (or a
/// preview, when nothing was read).
#[derive(Clone, Debug, Default)]
pub struct TargetFiles {
    /// True when nothing was read (dry run before pacstrap).
    pub preview: bool,
    /// `Exec=` of the desktop's session file.
    pub session_exec: Option<String>,
    /// `/usr/share/snapper/config-templates/default`.
    pub snapper_template: Option<String>,
    /// `/etc/conf.d/snapper`.
    pub snapper_confd: Option<String>,
    /// `/etc/default/grub`.
    pub grub_default: Option<String>,
}

impl TargetFiles {
    pub fn preview() -> TargetFiles {
        TargetFiles {
            preview: true,
            ..TargetFiles::default()
        }
    }

    /// Read from the target root `root` (`/mnt`, or `/` on first boot);
    /// `session` is the catalog desktop's session name.
    pub fn read(root: &str, session: Option<&str>) -> TargetFiles {
        let root = root.trim_end_matches('/');
        let read = |p: &str| std::fs::read_to_string(format!("{root}{p}")).ok();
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
        }
    }
}

/// Everything the installation phases need besides the plan.
pub struct Inputs<'a> {
    pub cfg: &'a InstallConfig,
    pub catalog: &'a Catalog,
    pub facts: &'a Facts,
    /// `catalog.resolve(...)` for the configuration.
    pub sel: &'a Selection,
    /// The live system's `/etc/pacman.conf`.
    pub live_pacman_conf: &'a str,
    pub rot_version: &'a str,
    /// Receipt timestamp (this crate reads no clock).
    pub created: &'a str,
}

/// Where commands and files go: the mounted target through `arch-chroot`,
/// or the running system (first boot).
struct Root<'a> {
    dir: &'a str,
}

impl Root<'_> {
    fn path(&self, p: &str) -> String {
        format!("{}{p}", self.dir)
    }

    /// `program args…` inside the target.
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

    /// Give `s` a recovery note: what is wrong if it fails, and the exact
    /// command to repeat once the cause is fixed.
    fn note(&self, mut s: Step, consequence: &str) -> Step {
        let state = if self.dir.is_empty() {
            "The installed system keeps running".to_string()
        } else {
            format!(
                "The base system is installed in {} but not finished",
                self.dir
            )
        };
        s.recovery = format!(
            "{state}: {consequence}. Fix the cause shown above, then repeat this step as root (`{}`; file contents are in {LOG_PATH}) and the steps after it, which are listed there too. Every step can be repeated safely.",
            s.display()
        );
        s
    }
}

/// A planned installation.
pub struct Install<'a> {
    pub inputs: Inputs<'a>,
    pub plan: &'a Plan,
    pub boot: Bootloader,
    /// Exactly what pacstrap installs (never AUR packages).
    pub packages: BTreeSet<String>,
    pub kernels: Vec<Kernel>,
}

fn kernels(packages: &BTreeSet<String>) -> Vec<Kernel> {
    KERNELS
        .iter()
        .filter(|k| packages.contains(**k))
        .filter_map(|k| Kernel::for_package(k))
        .collect()
}

impl<'a> Install<'a> {
    pub fn new(inputs: Inputs<'a>, plan: &'a Plan) -> Result<Install<'a>> {
        let boot = match bootloader(plan) {
            Ok(b) => b,
            Err(e) => bail!("Rot cannot install a boot loader here: {e}."),
        };
        let mut packages = inputs.sel.repo.clone();
        packages.insert("mkinitcpio".into());
        packages.insert(
            match plan.request.filesystem {
                Filesystem::Btrfs => "btrfs-progs",
                Filesystem::Ext4 => "e2fsprogs",
                Filesystem::Xfs => "xfsprogs",
            }
            .into(),
        );
        if plan
            .volumes
            .iter()
            .any(|v| v.fstype.as_deref() == Some("vfat"))
        {
            packages.insert("dosfstools".into());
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
        let kernels = kernels(&packages);
        if kernels.is_empty() {
            bail!(
                "No kernel is selected. Keep the kernel group of this platform (kernel, kernel-arm64 or asahi), or add kernel-lts or kernel-zen."
            );
        }
        Ok(Install {
            inputs,
            plan,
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
        let mut repos: Vec<Repository> = i
            .catalog
            .repositories_for(&i.facts.platform)
            .into_iter()
            .cloned()
            .collect();
        if let Some(server) = rot_server {
            // pacstrap reads Rot's packages from the given server (the live
            // medium's copy) even while the public repository is unpublished.
            repos.retain(|r| r.id != "rot");
            if let Some(mut rot) = i
                .catalog
                .repositories
                .iter()
                .find(|r| r.id == "rot")
                .cloned()
            {
                rot.servers = vec![server.to_string()];
                rot.published = true;
                repos.push(rot);
            }
        }
        let refs: Vec<&Repository> = repos.iter().collect();
        let mut conf = files::pacman_conf(i.live_pacman_conf, &refs, i.cfg.multilib);
        if let Some(s) = rot_server.filter(|s| s.starts_with("file://")) {
            // A local copy of Rot's packages (live medium) is not signed.
            conf = conf.replace(
                &format!("[rot]\nServer = {s}"),
                &format!("[rot]\nSigLevel = Optional TrustAll\nServer = {s}"),
            );
        }
        conf
    }

    /// The installed system's `/etc/pacman.conf`.
    pub fn target_pacman_conf(&self) -> String {
        self.repos(None)
    }

    /// Phase 1: pacstrap's pacman.conf on the live system, then pacstrap.
    pub fn pacstrap_steps(&self) -> Vec<Step> {
        let t = &self.plan.request.target;
        let conf = self.repos(self.inputs.cfg.rot_repo.as_deref());
        let mut write = write_file_step(PACSTRAP_CONF, &conf, 0o644);
        write.label = "Write the pacman configuration for pacstrap".into();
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
            "The new file systems are mounted at {t}, but the system is incomplete. Check the network (`ping archlinux.org`; Wi-Fi with `iwctl` or `nmtui`) and the mirrors in /etc/pacman.d/mirrorlist, then repeat the command (pacstrap skips what is already installed): `{}`. Then continue with the remaining steps listed in {LOG_PATH}. To give up instead: umount -R {t}{}.",
            pacstrap.display(),
            if self.plan.luks.is_some() {
                "; cryptsetup close cryptroot"
            } else {
                ""
            }
        );
        // `pacstrap -K` initializes the target's keyring with pacman-key,
        // which leaves gpg-agent running with its home inside the target;
        // that keeps /mnt busy and `umount -R` fails at the end.
        let gnupg = format!("{t}/etc/pacman.d/gnupg");
        let stop_agents = Step::new(
            "Stop the key-management agents pacstrap started in the target",
            "gpgconf",
            ["--homedir", gnupg.as_str(), "--kill", "all"],
            format!(
                "Harmless if it fails: the agent only keeps {t} busy; `gpgconf --homedir {gnupg} --kill all` stops it."
            ),
        );
        vec![write, pacstrap, stop_agents]
    }

    /// The root file system as the kernel command line names it.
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
        files::kernel_cmdline(&self.root_spec(), &[])
    }

    fn nvidia(&self) -> bool {
        self.packages.iter().any(|p| {
            matches!(
                p.as_str(),
                "nvidia" | "nvidia-dkms" | "nvidia-open" | "nvidia-open-dkms"
            )
        })
    }

    /// Phase 2: everything after pacstrap, receipt last.
    pub fn configure_steps(&self, tf: &TargetFiles) -> Result<Vec<Step>> {
        let r = self.root();
        let cfg = self.inputs.cfg;
        let mut v = Vec::new();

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

        system_identity(&r, cfg, &self.packages, &self.inputs.facts.platform, &mut v);
        accounts(&r, cfg, &mut v);

        // Initramfs: the drop-in and command line first, then build.
        let cmdline = self.cmdline();
        v.push(r.note(
            r.write(
                "/etc/mkinitcpio.conf.d/rot.conf",
                &files::mkinitcpio_dropin(self.plan.luks.is_some(), self.nvidia()),
                0o644,
            ),
            "the initramfs configuration is incomplete",
        ));
        v.push(r.note(
            r.write("/etc/kernel/cmdline", &format!("{cmdline}\n"), 0o644),
            "the kernel command line file is missing",
        ));
        v.push(r.note(
            r.cmd("Build the initramfs images", "mkinitcpio", ["-P"]),
            "the system cannot boot until the initramfs images are built",
        ));

        self.bootloader_steps(&r, &cmdline, tf, &mut v)?;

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
        services(&r, cfg, self.inputs.catalog, &self.packages, tf, &mut v);
        self.snapper(&r, tf, &mut v)?;

        let receipt = self.receipt()?;
        let mut rs = r.write(RECEIPT_PATH, &receipt.to_toml()?, 0o644);
        rs.label = format!("Write the installation receipt {RECEIPT_PATH}");
        v.push(r.note(
            rs,
            "the system works, but `rot` cannot tell which partitions and boot files belong to Rot",
        ));
        Ok(v)
    }

    /// Both phases in order (for previews; a real run reads [`TargetFiles`]
    /// between them).
    pub fn steps(&self, tf: &TargetFiles) -> Result<Vec<Step>> {
        let mut v = self.pacstrap_steps();
        v.extend(self.configure_steps(tf)?);
        Ok(v)
    }

    fn efi_arch(&self) -> &'static str {
        if self.plan.platform == "pc" {
            "x64"
        } else {
            "aa64"
        }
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
                            ["install", "--esp-path=/boot"],
                        ),
                        unbootable,
                    ));
                    let default = self.kernels[0].entry_name(false);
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
                    let esp = self
                        .plan
                        .volume(Role::Esp)
                        .and_then(|e| e.check.clone())
                        .ok_or_else(|| {
                            anyhow::anyhow!("the shared EFI system partition has no identity check")
                        })?;
                    v.push(r.note(
                        Step::new(
                            format!("Copy systemd-boot to EFI/rot/{file} on the shared EFI system partition"),
                            "install",
                            ["-D", "-m", "0644", &src, &dst],
                            "",
                        )
                        .check(DeviceCheck::Partition(esp.clone())),
                        unbootable,
                    ));
                    let loader = format!("\\EFI\\rot\\{file}");
                    let part = esp.partn.to_string();
                    v.push(r.note(
                        Step::new(
                            "Add the firmware boot entry \"Rot\"",
                            "efibootmgr",
                            [
                                "--create",
                                "--disk",
                                &esp.disk.path,
                                "--part",
                                &part,
                                "--label",
                                "Rot",
                                "--loader",
                                &loader,
                            ],
                            "",
                        )
                        .check(DeviceCheck::Partition(esp)),
                        "the firmware has no boot entry for Rot yet (choose EFI/rot in the firmware's boot menu meanwhile)",
                    ));
                    // No loader.conf on a shared ESP: the menu timeout is an
                    // EFI variable read only by systemd-boot.
                    v.push(r.note(
                        Step::new(
                            "Show the systemd-boot menu for 5 seconds (EFI variable)",
                            "bootctl",
                            ["set-timeout", "5"],
                            "",
                        ),
                        "the boot menu is hidden; hold Space while starting to show it",
                    ));
                }
                for k in &self.kernels {
                    for fallback in [false, true] {
                        v.push(r.note(
                            r.write(
                                &format!("/boot/loader/entries/{}", k.entry_name(fallback)),
                                &files::loader_entry(k, cmdline, fallback),
                                0o644,
                            ),
                            "the boot menu lacks this entry",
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
                let mut vars = vec![("GRUB_CMDLINE_LINUX", gc.as_str())];
                // /boot is on the encrypted root only with kernels on the root fs.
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
                        if *removable {
                            a.extend(["--removable".into(), "--no-nvram".into()]);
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
                    _ => unreachable!("matched GRUB above"),
                };
                v.push(r.note(install, unbootable));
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

    /// The receipt the last step writes.
    pub fn receipt(&self) -> Result<Receipt> {
        let i = &self.inputs;
        let mut rc = Receipt::from_plan(self.plan, i.rot_version, i.created);
        let entries: Vec<String> = self
            .kernels
            .iter()
            .flat_map(|k| [k.entry_name(false), k.entry_name(true)])
            .collect();
        let mut esp_paths = Vec::new();
        match &self.boot {
            Bootloader::SystemdBoot => {
                rc.boot_entries = entries
                    .iter()
                    .map(|e| format!("systemd-boot:{e}"))
                    .collect();
                esp_paths.extend(entries.iter().map(|e| format!("loader/entries/{e}")));
            }
            Bootloader::SystemdBootShared => {
                rc.boot_entries = entries
                    .iter()
                    .map(|e| format!("systemd-boot:{e}"))
                    .collect();
                rc.boot_entries.push("efi-boot-entry:Rot".into());
                esp_paths.push(format!("EFI/rot/systemd-boot{}.efi", self.efi_arch()));
            }
            Bootloader::GrubEfi {
                removable: false, ..
            } => {
                rc.boot_entries = vec![
                    "grub:/boot/grub/grub.cfg".into(),
                    "efi-boot-entry:rot".into(),
                ];
                esp_paths.push(format!("EFI/rot/grub{}.efi", self.efi_arch()));
            }
            // EFI/BOOT/BOOTAA64.EFI on the Asahi ESP is not a path the
            // receipt may name (shared-ESP rule); the ESP itself is recorded.
            Bootloader::GrubEfi { .. } | Bootloader::GrubBios { .. } => {
                rc.boot_entries = vec!["grub:/boot/grub/grub.cfg".into()];
            }
        }
        if let Some(esp) = rc.esp.as_mut() {
            esp.paths_written = esp_paths;
        }
        rc.packages = self.packages.iter().cloned().collect();
        rc.validate()?;
        Ok(rc)
    }
}

/// `/etc/fstab` entries for a plan: every mount by file-system UUID (inside
/// the LUKS volume for an encrypted root) and the swap file.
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

/// Locale, console, host name and time zone.
fn system_identity(
    r: &Root,
    cfg: &InstallConfig,
    packages: &BTreeSet<String>,
    platform: &str,
    v: &mut Vec<Step>,
) {
    let mut locales = vec![cfg.locale.as_str()];
    locales.extend(cfg.extra_locales.iter().map(String::as_str));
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
    if platform == "pc" {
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

/// The first user, its password, root and sudo.
fn accounts(r: &Root, cfg: &InstallConfig, v: &mut Vec<Step>) {
    let u = &cfg.user;
    let mut args: Vec<&str> = vec!["-m"];
    if u.admin {
        args.extend(["-G", "wheel"]);
    }
    if !u.full_name.is_empty() {
        args.extend(["-c", u.full_name.as_str()]);
    }
    args.push(u.name.as_str());
    let nologin = "nobody can log in yet";
    v.push(r.note(
        r.cmd(format!("Create the user {}", u.name), "useradd", args),
        nologin,
    ));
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

/// Services for what is installed, the desktop's login manager and its
/// configuration.
fn services(
    r: &Root,
    cfg: &InstallConfig,
    catalog: &Catalog,
    packages: &BTreeSet<String>,
    tf: &TargetFiles,
    v: &mut Vec<Step>,
) {
    let has = |p: &str| packages.contains(p);
    let mut units: Vec<&str> = Vec::new();
    if has("networkmanager") {
        units.push("NetworkManager.service");
    }
    units.extend(["systemd-timesyncd.service", "fstrim.timer"]);
    if has("bluez") {
        units.push("bluetooth.service");
    }
    if has("cups") {
        units.push("cups.socket");
    }
    let desktop = cfg.desktop(catalog).and_then(|d| catalog.desktop(d));
    if let Some(d) = desktop {
        if d.login == "greetd" && has("greetd") {
            let exec = tf.session_exec.clone().unwrap_or_else(|| d.session.clone());
            v.push(r.note(
                r.write("/etc/greetd/config.toml", &files::greetd_config(&exec), 0o644),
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

/// `--firstboot`: configure an installed system (the Apple Silicon image)
/// in place. `packages` are installed with pacman first.
pub fn firstboot_steps(inputs: &Inputs, tf: &TargetFiles) -> Vec<Step> {
    let r = Root { dir: "" };
    let cfg = inputs.cfg;
    let packages: BTreeSet<String> = inputs.sel.repo.clone();
    let mut v = Vec::new();
    let mut args = vec!["-S", "--needed", "--noconfirm"];
    args.extend(packages.iter().map(String::as_str));
    v.push(r.note(
        Step::new(
            format!("Install {} selected packages", packages.len()),
            "pacman",
            args,
            "",
        ),
        "the selected packages are not installed; check the network (`nmtui`) and repeat",
    ));
    system_identity(&r, cfg, &packages, &inputs.facts.platform, &mut v);
    accounts(&r, cfg, &mut v);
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
    services(&r, cfg, inputs.catalog, &packages, tf, &mut v);
    v
}
