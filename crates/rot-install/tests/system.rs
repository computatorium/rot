//! Installation step lists for the supported layouts, against rot-storage's
//! fixture disks. Nothing here touches the host.

use std::collections::BTreeSet;

use rot_core::catalog::{BUILTIN, Catalog, Selection};
use rot_install::config::{Facts, InstallConfig, StorageChoice, User};
use rot_install::system::{
    Bootloader, Inputs, Install, TargetFiles, USER_SECRET, bootloader, fstab_entries,
};
use rot_storage::inspect::EspInfo;
use rot_storage::plan::Role;
use rot_storage::units::{GIB, MIB};
use rot_storage::*;
use rot_sys::hw::system::Platform;
use rot_sys::secret::Secret;

fn fixture(name: &str) -> &'static str {
    match name {
        "nvme_empty" => include_str!("../../rot-storage/tests/fixtures/nvme_empty.json"),
        "windows" => include_str!("../../rot-storage/tests/fixtures/windows.json"),
        "mounted" => include_str!("../../rot-storage/tests/fixtures/mounted.json"),
        "apple" => include_str!("../../rot-storage/tests/fixtures/apple.json"),
        _ => panic!("no fixture {name}"),
    }
}

fn ids() -> Ids {
    Ids {
        disk_guid: "11111111-1111-4111-8111-111111111111".into(),
        esp_partuuid: "22222222-2222-4222-8222-222222222222".into(),
        boot_partuuid: "33333333-3333-4333-8333-333333333333".into(),
        bios_boot_partuuid: "44444444-4444-4444-8444-444444444444".into(),
        root_partuuid: "55555555-5555-4555-8555-555555555555".into(),
        luks_uuid: "66666666-6666-4666-8666-666666666666".into(),
        root_fs_uuid: "77777777-7777-4777-8777-777777777777".into(),
        boot_fs_uuid: "88888888-8888-4888-8888-888888888888".into(),
        esp_volid: "1A2B3C4D".into(),
        boot_volid: "5E6F7A8B".into(),
    }
}

const PASSWORD: &str = "correct horse battery staple";
const STOCK: &str = "[options]\nArchitecture = auto\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n\n[extra]\nInclude = /etc/pacman.d/mirrorlist\n\n#[multilib]\n#Include = /etc/pacman.d/mirrorlist\n";

fn cfg(profile: &str) -> InstallConfig {
    InstallConfig {
        hostname: "rotbox".into(),
        user: User {
            name: "ada".into(),
            full_name: "Ada Lovelace".into(),
            admin: true,
        },
        locale: "en_US.UTF-8".into(),
        extra_locales: vec![],
        keymap: "de-latin1".into(),
        timezone: "Europe/Berlin".into(),
        profile: profile.into(),
        add_groups: BTreeSet::new(),
        remove_groups: BTreeSet::new(),
        exclude_packages: BTreeSet::new(),
        desktop: None,
        multilib: false,
        update_check: true,
        rot_repo: Some("file:///opt/rot/repo".into()),
        storage: None,
    }
}

fn facts(platform: &str) -> Facts {
    Facts {
        platform: platform.into(),
        locales: ["en_US.UTF-8".to_string()].into(),
        timezones: ["Europe/Berlin".to_string()].into(),
        keymaps: ["de-latin1".to_string()].into(),
    }
}

struct Case {
    cfg: InstallConfig,
    facts: Facts,
    catalog: Catalog,
    sel: Selection,
    plan: Plan,
}

impl Case {
    fn new(cfg: InstallConfig, platform: &str, plan: Plan) -> Case {
        let catalog = Catalog::parse(BUILTIN).unwrap();
        let facts = facts(platform);
        assert!(
            cfg.validate(&catalog, &facts).is_empty(),
            "{:?}",
            cfg.validate(&catalog, &facts)
        );
        let sel = catalog
            .resolve(
                &cfg.groups(&catalog),
                cfg.desktop(&catalog),
                &cfg.exclude_packages,
                platform,
                cfg.multilib,
            )
            .unwrap();
        Case {
            cfg,
            facts,
            catalog,
            sel,
            plan,
        }
    }

    fn install(&self) -> Install<'_> {
        Install::new(
            Inputs {
                cfg: &self.cfg,
                catalog: &self.catalog,
                facts: &self.facts,
                sel: &self.sel,
                live_pacman_conf: STOCK,
                rot_version: "0.1.0",
                created: "2026-12-08T00:00:00Z",
            },
            &self.plan,
        )
        .unwrap()
    }
}

fn target_files() -> TargetFiles {
    TargetFiles {
        preview: false,
        session_exec: Some("sway".into()),
        snapper_template: Some("SUBVOLUME=\"/\"\nNUMBER_LIMIT=\"50\"\n".into()),
        snapper_confd: Some("## comment\nSNAPPER_CONFIGS=\"\"\n".into()),
        grub_default: Some(
            "GRUB_DEFAULT=0\nGRUB_CMDLINE_LINUX=\"\"\n#GRUB_ENABLE_CRYPTODISK=y\n".into(),
        ),
    }
}

/// The argv of a step, as one string, for matching.
fn line(s: &Step) -> String {
    std::iter::once(s.program.as_str())
        .chain(s.args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ")
}

fn pos(steps: &[Step], f: impl Fn(&Step) -> bool) -> usize {
    steps
        .iter()
        .position(f)
        .unwrap_or_else(|| panic!("step not found in {:#?}", labels(steps)))
}

fn labels(steps: &[Step]) -> Vec<&str> {
    steps.iter().map(|s| s.label.as_str()).collect()
}

fn writes<'a>(steps: &'a [Step], path: &str) -> &'a str {
    let s = steps
        .iter()
        .find(|s| s.program == "install" && s.args.last().is_some_and(|a| a == path))
        .unwrap_or_else(|| panic!("no write of {path}"));
    match &s.input {
        StepInput::Text(t) => t,
        _ => panic!("write without contents"),
    }
}

/// Ordering invariants every installation must satisfy, and no secret in
/// any argument or logged text.
fn check_invariants(steps: &[Step]) {
    let pacstrap = pos(steps, |s| s.program == "pacstrap");
    let first_chroot = pos(steps, |s| s.program == "arch-chroot");
    assert!(pacstrap < first_chroot, "pacstrap before every chroot step");
    let conf = pos(steps, |s| {
        s.args
            .last()
            .is_some_and(|a| a.ends_with("/run/rot-install/pacman.conf"))
    });
    assert!(conf < pacstrap);
    let dropin = pos(steps, |s| {
        s.args
            .last()
            .is_some_and(|a| a.ends_with("/etc/mkinitcpio.conf.d/rot.conf"))
    });
    let cmdline = pos(steps, |s| {
        s.args
            .last()
            .is_some_and(|a| a.ends_with("/etc/kernel/cmdline"))
    });
    let vconsole = pos(steps, |s| {
        s.args
            .last()
            .is_some_and(|a| a.ends_with("/etc/vconsole.conf"))
    });
    let mkinit = pos(steps, |s| line(s).contains(" mkinitcpio -P"));
    assert!(dropin < mkinit && cmdline < mkinit && vconsole < mkinit);
    let boot = pos(steps, |s| {
        let l = line(s);
        l.contains("bootctl") || l.contains("grub-install") || l.contains("systemd-boot")
    });
    assert!(mkinit < boot, "boot loader after mkinitcpio");
    let last = steps.last().unwrap();
    assert!(
        last.args
            .last()
            .unwrap()
            .ends_with("/var/lib/rot/receipt.toml")
    );
    for s in steps {
        assert!(!s.recovery.is_empty(), "{} has a recovery note", s.label);
        assert!(!line(s).contains(PASSWORD));
        if let StepInput::Text(t) = &s.input {
            assert!(!t.contains(PASSWORD));
        }
        // AUR packages never reach pacstrap.
        if s.program == "pacstrap" {
            assert!(!s.args.iter().any(|a| a == "paru" || a == "dwm"));
        }
    }
    let pw = pos(steps, |s| s.input == StepInput::Secret(USER_SECRET.into()));
    assert!(line(&steps[pw]).ends_with("chpasswd"));
}

/// Dry-run the steps through rot-storage's executor with the secrets set:
/// the log names secrets only as `<secret:…>`.
fn check_log_has_no_secret(steps: &[Step]) {
    struct Never;
    impl Runner for Never {
        fn run(
            &self,
            _: &Step,
            _: rot_sys::process::Cmd,
            _: &rot_sys::cancel::CancelToken,
            _: &mut dyn FnMut(rot_sys::process::Stream, &str),
        ) -> anyhow::Result<Outcome> {
            panic!("a dry run runs nothing")
        }
    }
    let mut log = Vec::new();
    {
        let mut ex = Executor::new(&Never, &mut log);
        ex.dry_run = true;
        ex.secret(USER_SECRET, Secret::new(format!("ada:{PASSWORD}")));
        ex.secret(LUKS_SECRET, Secret::new(PASSWORD.into()));
        run_steps("system", steps, &ex).unwrap();
    }
    let text = String::from_utf8(log).unwrap();
    assert!(!text.contains(PASSWORD));
    assert!(text.contains("<secret:user>"));
}

fn uefi_erase_btrfs_luks() -> Case {
    let s = Snapshot::from_lsblk_json(fixture("nvme_empty"), Platform::Pc, Firmware::Uefi).unwrap();
    let disk = s.storage.disk("/dev/nvme0n1").unwrap().stable_id();
    let mut choice = StorageChoice::new(Mode::Erase { disk });
    choice.encrypt = true;
    let plan = plan(&choice.request(ids()), &s).unwrap();
    Case::new(cfg("standard"), "pc", plan)
}

#[test]
fn uefi_erase_btrfs_luks_systemd_boot() {
    let c = uefi_erase_btrfs_luks();
    let i = c.install();
    assert_eq!(i.boot, Bootloader::SystemdBoot);
    let steps = i.steps(&target_files()).unwrap();
    check_invariants(&steps);
    check_log_has_no_secret(&steps);

    let pacstrap = steps.iter().find(|s| s.program == "pacstrap").unwrap();
    assert_eq!(
        &pacstrap.args[..4],
        ["-K", "-C", "/run/rot-install/pacman.conf", "/mnt"]
    );
    for p in [
        "linux",
        "btrfs-progs",
        "cryptsetup",
        "snapper",
        "zram-generator",
        "mkinitcpio",
    ] {
        assert!(pacstrap.args.iter().any(|a| a == p), "{p} installed");
    }
    assert!(!pacstrap.args.iter().any(|a| a == "grub"));
    let live = writes(&steps, "/run/rot-install/pacman.conf");
    assert!(live.contains("[rot]\nSigLevel = Optional TrustAll\nServer = file:///opt/rot/repo"));
    let target = writes(&steps, "/mnt/etc/pacman.conf");
    // The public Rot repository is unpublished: installed systems must not
    // reference it (pacman -Syu would fail), nor the live medium's copy.
    assert!(!target.contains("file://") && !target.contains("[rot]"));

    let fstab = writes(&steps, "/mnt/etc/fstab");
    assert!(fstab.contains(
        "UUID=77777777-7777-4777-8777-777777777777 / btrfs noatime,compress=zstd,subvol=/@ 0 0"
    ));
    assert!(fstab.contains("UUID=1A2B-3C4D /boot vfat umask=0077 0 2"));
    assert!(fstab.contains(" /.snapshots btrfs "));
    let cmdline = writes(&steps, "/mnt/etc/kernel/cmdline");
    assert_eq!(
        cmdline,
        "rd.luks.name=66666666-6666-4666-8666-666666666666=cryptroot root=/dev/mapper/cryptroot rootflags=subvol=@ rw\n"
    );
    assert!(writes(&steps, "/mnt/etc/mkinitcpio.conf.d/rot.conf").contains("sd-encrypt"));
    assert!(writes(&steps, "/mnt/boot/loader/loader.conf").starts_with("default rot-linux.conf\n"));
    assert!(
        writes(&steps, "/mnt/boot/loader/entries/rot-linux-fallback.conf")
            .contains("initrd  /initramfs-linux-fallback.img\noptions rd.luks.name=")
    );
    assert!(writes(&steps, "/mnt/etc/vconsole.conf").contains("FONT=ter-v16n"));
    assert!(writes(&steps, "/mnt/etc/greetd/config.toml").contains("--cmd sway"));
    assert!(writes(&steps, "/mnt/etc/snapper/configs/root").contains("NUMBER_LIMIT=\"10\""));
    assert!(writes(&steps, "/mnt/etc/conf.d/snapper").contains("SNAPPER_CONFIGS=\"root\""));
    assert!(writes(&steps, "/mnt/etc/sudoers.d/10-rot-wheel").contains("%wheel"));
    for unit in [
        "NetworkManager.service",
        "greetd.service",
        "bluetooth.service",
        "snapper-cleanup.timer",
        "rot-update-check.timer",
        "fstrim.timer",
    ] {
        assert!(
            steps
                .iter()
                .any(|s| line(s).ends_with(&format!("systemctl enable {unit}"))),
            "{unit}"
        );
    }
    assert!(
        steps
            .iter()
            .any(|s| line(s) == "arch-chroot /mnt useradd -m -G wheel -c Ada Lovelace ada")
    );
    assert!(
        steps
            .iter()
            .any(|s| line(s) == "arch-chroot /mnt passwd -l root")
    );

    let receipt = Receipt::from_toml(writes(&steps, "/mnt/var/lib/rot/receipt.toml")).unwrap();
    assert!(receipt.packages.contains(&"linux".to_string()));
    assert!(
        receipt
            .boot_entries
            .contains(&"systemd-boot:rot-linux.conf".to_string())
    );
    assert_eq!(
        receipt.esp.unwrap().paths_written,
        [
            "loader/entries/rot-linux.conf",
            "loader/entries/rot-linux-fallback.conf"
        ]
    );

    // A preview without target files still lists every step.
    assert_eq!(i.steps(&TargetFiles::preview()).unwrap().len(), steps.len());
    // A real run without the snapper template stops instead of guessing.
    let mut tf = target_files();
    tf.snapper_template = None;
    assert!(i.configure_steps(&tf).is_err());
}

#[test]
fn alongside_windows_xbootldr_leaves_the_shared_esp_alone() {
    let mut s =
        Snapshot::from_lsblk_json(fixture("windows"), Platform::Pc, Firmware::Uefi).unwrap();
    s.inspection.esps.insert(
        "/dev/nvme0n1p1".into(),
        Ok(EspInfo {
            free: 60 * MIB,
            windows: true,
            ..Default::default()
        }),
    );
    s.inspection.fs.insert(
        "/dev/nvme0n1p3".into(),
        rot_storage::inspect::FsState::Shrinkable { min: 100 * GIB },
    );
    let spaces = rot_storage::alongside::spaces(&s);
    let free = spaces.spaces.iter().find(|sp| !sp.shrinks()).unwrap();
    let mode = Mode::Alongside {
        disk: free.disk_id.clone(),
        target: free.target.clone(),
    };
    let mut choice = StorageChoice::new(mode);
    choice.filesystem = Filesystem::Ext4;
    let plan = plan(&choice.request(ids()), &s).unwrap();
    assert_eq!(plan.boot, BootLocation::Xbootldr);
    let c = Case::new(cfg("console"), "pc", plan);
    let i = c.install();
    assert_eq!(i.boot, Bootloader::SystemdBootShared);
    let steps = i.steps(&target_files()).unwrap();
    check_invariants(&steps);
    // Only EFI/rot/ is written on the shared ESP (/mnt/efi); no bootctl install.
    for s in &steps {
        for a in &s.args {
            if a.starts_with("/mnt/efi") {
                assert_eq!(a, "/mnt/efi/EFI/rot/systemd-bootx64.efi");
            }
        }
        assert!(!line(s).contains("bootctl install"));
    }
    let copy = steps
        .iter()
        .find(|s| line(s).contains("/mnt/efi/EFI/rot/"))
        .unwrap();
    assert!(matches!(&copy.checks[..], [DeviceCheck::Partition(c)] if c.path == "/dev/nvme0n1p1"));
    let efi = steps.iter().find(|s| s.program == "efibootmgr").unwrap();
    assert!(line(efi).contains(
        "--disk /dev/nvme0n1 --part 1 --label Rot --loader \\EFI\\rot\\systemd-bootx64.efi"
    ));
    assert!(
        writes(&steps, "/mnt/boot/loader/entries/rot-linux.conf").contains("root=UUID=77777777")
    );
    let fstab = writes(&steps, "/mnt/etc/fstab");
    assert!(
        fstab.contains("UUID=5E6F-7A8B /boot vfat umask=0077 0 2"),
        "{fstab}"
    );
    assert!(fstab.contains(" /efi vfat "));
    let receipt = Receipt::from_toml(writes(&steps, "/mnt/var/lib/rot/receipt.toml")).unwrap();
    assert_eq!(
        receipt.esp.unwrap().paths_written,
        ["EFI/rot/systemd-bootx64.efi"]
    );
    // Console profile: no desktop, no greeter, no snapper.
    assert!(
        !steps
            .iter()
            .any(|s| line(s).contains("greetd") || line(s).contains("snapper"))
    );
}

#[test]
fn bios_erase_ext4_grub() {
    let s = Snapshot::from_lsblk_json(fixture("nvme_empty"), Platform::Pc, Firmware::Bios).unwrap();
    let disk = s.storage.disk("/dev/nvme0n1").unwrap().stable_id();
    let mut choice = StorageChoice::new(Mode::Erase { disk });
    choice.filesystem = Filesystem::Ext4;
    choice.swap = Swap::None;
    let plan = plan(&choice.request(ids()), &s).unwrap();
    let c = Case::new(cfg("minimal"), "pc", plan);
    let i = c.install();
    assert_eq!(
        i.boot,
        Bootloader::GrubBios {
            disk: "/dev/nvme0n1".into()
        }
    );
    assert!(i.packages.contains("grub") && !i.packages.contains("efibootmgr"));
    let steps = i.steps(&target_files()).unwrap();
    check_invariants(&steps);
    let gi = steps
        .iter()
        .find(|s| line(s).contains("grub-install"))
        .unwrap();
    assert_eq!(
        line(gi),
        "arch-chroot /mnt grub-install --target=i386-pc /dev/nvme0n1"
    );
    assert!(matches!(&gi.checks[..], [DeviceCheck::Disk(d)] if d.ptuuid.is_none()));
    let g = writes(&steps, "/mnt/etc/default/grub");
    assert!(g.contains("GRUB_CMDLINE_LINUX=\"\"\n") && !g.contains("GRUB_ENABLE_CRYPTODISK=\"y\""));
    let mk = pos(&steps, |s| {
        line(s).contains("grub-mkconfig -o /boot/grub/grub.cfg")
    });
    assert!(pos(&steps, |s| line(s).contains("grub-install")) < mk);
    let fstab = writes(&steps, "/mnt/etc/fstab");
    assert!(fstab.contains("UUID=77777777-7777-4777-8777-777777777777 / ext4 noatime 0 1"));
    assert!(fstab.contains("UUID=88888888-8888-4888-8888-888888888888 /boot ext4 defaults 0 2"));
    // Swap "none": zram is not configured.
    assert!(
        !steps
            .iter()
            .any(|s| line(s).contains("zram-generator.conf"))
    );
    let receipt = Receipt::from_toml(writes(&steps, "/mnt/var/lib/rot/receipt.toml")).unwrap();
    assert!(receipt.esp.is_none());
}

#[test]
fn manual_reused_esp_encrypted_root_uses_grub_with_cryptodisk() {
    let mut m =
        Snapshot::from_lsblk_json(fixture("mounted"), Platform::Pc, Firmware::Uefi).unwrap();
    for d in m.storage.all.iter_mut() {
        d.mountpoints.clear();
    }
    m.storage = rot_storage::lsblk::assemble(m.storage.all.clone());
    m.inspection.esps.insert(
        "/dev/sda1".into(),
        Ok(EspInfo {
            free: 400 * MIB,
            ..Default::default()
        }),
    );
    let mut choice = StorageChoice::new(Mode::Manual {
        root: "0b9a8c7d-0003-4000-8000-000000000003".into(),
    });
    choice.esp = EspChoice::Reuse {
        partuuid: "0b9a8c7d-0001-4000-8000-000000000001".into(),
    };
    choice.encrypt = true;
    choice.swap = Swap::File { bytes: 2 * GIB };
    let plan = plan(&choice.request(ids()), &m).unwrap();
    assert_eq!(plan.boot, BootLocation::RootFs);
    let c = Case::new(cfg("bare"), "pc", plan);
    let i = c.install();
    assert_eq!(
        i.boot,
        Bootloader::GrubEfi {
            target: "x86_64-efi",
            efi_dir: "/efi",
            removable: false
        }
    );
    let steps = i.steps(&target_files()).unwrap();
    check_invariants(&steps);
    let g = writes(&steps, "/mnt/etc/default/grub");
    assert!(g.contains(
        "GRUB_CMDLINE_LINUX=\"rd.luks.name=66666666-6666-4666-8666-666666666666=cryptroot\""
    ));
    assert!(g.contains("GRUB_ENABLE_CRYPTODISK=\"y\""));
    // GRUB reads /etc/default/grub (cryptodisk) when it is installed.
    let w = pos(&steps, |s| {
        s.args.last().is_some_and(|a| a == "/mnt/etc/default/grub")
    });
    let gi = pos(&steps, |s| line(s).contains("grub-install"));
    assert!(w < gi);
    assert_eq!(
        line(&steps[gi]),
        "arch-chroot /mnt grub-install --target=x86_64-efi --efi-directory=/efi --boot-directory=/boot --bootloader-id=rot"
    );
    assert!(writes(&steps, "/mnt/etc/fstab").contains("/swap/swapfile none swap defaults 0 0"));
    let receipt = Receipt::from_toml(writes(&steps, "/mnt/var/lib/rot/receipt.toml")).unwrap();
    assert_eq!(receipt.esp.unwrap().paths_written, ["EFI/rot/grubx64.efi"]);
    // Bare profile: network and time synchronization only.
    assert!(
        steps
            .iter()
            .any(|s| line(s).ends_with("systemctl enable NetworkManager.service"))
    );
    assert!(
        steps
            .iter()
            .any(|s| line(s).ends_with("systemctl enable systemd-timesyncd.service"))
    );
}

#[test]
fn apple_silicon_removable_grub() {
    let mut s = Snapshot::from_lsblk_json(fixture("apple"), Platform::AppleSilicon, Firmware::Uefi)
        .unwrap();
    s.asahi_esp = Some("e6f7a8b9-0004-4000-8000-000000000004".into());
    s.inspection.esps.insert(
        "/dev/nvme0n1p4".into(),
        Ok(EspInfo {
            free: 450 * MIB,
            efi_dirs: vec!["BOOT".into()],
            ..Default::default()
        }),
    );
    let choice = StorageChoice::new(Mode::AppleFree { region_start: None });
    let plan = plan(&choice.request(ids()), &s).unwrap();
    let mut conf = cfg("minimal");
    conf.rot_repo = None;
    let c = Case::new(conf, "apple-silicon", plan);
    let i = c.install();
    assert_eq!(
        i.boot,
        Bootloader::GrubEfi {
            target: "arm64-efi",
            efi_dir: "/boot",
            removable: true
        }
    );
    assert_eq!(i.kernels[0].package, "linux-asahi");
    let steps = i.steps(&target_files()).unwrap();
    check_invariants(&steps);
    assert!(steps.iter().any(|s| line(s)
        == "arch-chroot /mnt grub-install --target=arm64-efi --efi-directory=/boot --boot-directory=/boot --removable --no-nvram"));
    assert!(!steps.iter().any(|s| line(s).contains("hwclock")));
    let live = writes(&steps, "/run/rot-install/pacman.conf");
    assert!(live.find("[asahi-alarm]").unwrap() < live.find("[core]").unwrap());

    // Kernels on the root file system cannot be booted by U-Boot's removable path.
    let mut rootfs = c.plan.clone();
    rootfs.boot = BootLocation::RootFs;
    assert!(bootloader(&rootfs).is_err());
}

#[test]
fn fstab_skips_nothing_and_uses_uuids() {
    let c = uefi_erase_btrfs_luks();
    let e = fstab_entries(&c.plan);
    assert_eq!(e.len(), c.plan.mounts.len());
    assert!(e.iter().all(|x| x.spec.starts_with("UUID=")));
    assert!(c.plan.volume(Role::Esp).is_some());
}

#[test]
fn no_kernel_is_refused() {
    let mut c = uefi_erase_btrfs_luks();
    c.sel.repo.remove("linux");
    let r = Install::new(
        Inputs {
            cfg: &c.cfg,
            catalog: &c.catalog,
            facts: &c.facts,
            sel: &c.sel,
            live_pacman_conf: STOCK,
            rot_version: "0.1.0",
            created: "now",
        },
        &c.plan,
    );
    assert!(r.is_err());
}

#[test]
fn firstboot_configures_in_place() {
    let c = uefi_erase_btrfs_luks();
    let inputs = Inputs {
        cfg: &c.cfg,
        catalog: &c.catalog,
        facts: &c.facts,
        sel: &c.sel,
        live_pacman_conf: STOCK,
        rot_version: "0.1.0",
        created: "now",
    };
    let steps = rot_install::system::firstboot_steps(&inputs, &target_files());
    assert_eq!(steps[0].program, "pacman");
    assert!(
        !steps
            .iter()
            .any(|s| s.program == "arch-chroot" || s.program == "pacstrap")
    );
    assert!(
        steps
            .iter()
            .any(|s| line(s) == "useradd -m -G wheel -c Ada Lovelace ada")
    );
    assert!(
        steps
            .iter()
            .any(|s| s.args.last().is_some_and(|a| a == "/etc/hostname"))
    );
    assert!(
        !steps
            .iter()
            .any(|s| line(s).contains("mkinitcpio") || line(s).contains("grub"))
    );
}
