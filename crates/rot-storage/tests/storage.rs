//! Planning, digests, revalidation, steps, execution and receipts against
//! fixture lsblk output. Nothing here touches the host.

use std::cell::RefCell;
use std::path::PathBuf;

use rot_storage::discover::boot_disk;
use rot_storage::execute::{ExecError, Outcome, Runner};
use rot_storage::inspect::{EspInfo, FsState};
use rot_storage::plan::Role;
use rot_storage::units::{GIB, MIB};
use rot_storage::*;
use rot_sys::cancel::CancelToken;
use rot_sys::hw::system::Platform;
use rot_sys::process::{Cmd, Stream};
use rot_sys::secret::Secret;

fn fixture(name: &str) -> &'static str {
    match name {
        "nvme_empty" => include_str!("fixtures/nvme_empty.json"),
        "windows" => include_str!("fixtures/windows.json"),
        "mounted" => include_str!("fixtures/mounted.json"),
        "luks" => include_str!("fixtures/luks.json"),
        "bitlocker" => include_str!("fixtures/bitlocker.json"),
        "apple" => include_str!("fixtures/apple.json"),
        _ => panic!("no fixture {name}"),
    }
}

fn snap(name: &str) -> Snapshot {
    Snapshot::from_lsblk_json(fixture(name), Platform::Pc, Firmware::Uefi).unwrap()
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

fn disk_id(s: &Snapshot, path: &str) -> String {
    s.storage.disk(path).unwrap().stable_id()
}

fn erase(s: &Snapshot, path: &str) -> Request {
    Request::new(
        Mode::Erase {
            disk: disk_id(s, path),
        },
        ids(),
    )
}

const WIN_ESP: &str = "a1b2c3d4-0001-4000-8000-000000000001";
const WIN_C: &str = "a1b2c3d4-0003-4000-8000-000000000003";
/// Partitions on the Windows disk Rot must never touch.
const WIN_UNTOUCHABLE: [&str; 3] = [
    "a1b2c3d4-0002-4000-8000-000000000002",
    WIN_C,
    "a1b2c3d4-0004-4000-8000-000000000004",
];

fn windows_inspected() -> Snapshot {
    let mut s = snap("windows");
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
        FsState::Shrinkable { min: 100 * GIB },
    );
    s
}

fn alongside(s: &Snapshot, target: AlongsideTarget) -> Request {
    Request::new(
        Mode::Alongside {
            disk: disk_id(s, "/dev/nvme0n1"),
            target,
        },
        ids(),
    )
}

fn shrink_request(s: &Snapshot) -> Request {
    alongside(
        s,
        AlongsideTarget::Shrink {
            partuuid: WIN_C.into(),
        },
    )
}

fn all_step_text(p: &Plan) -> Vec<String> {
    steps(p)
        .iter()
        .map(|s| {
            let mut t = s.args.join(" ");
            if let StepInput::Text(x) = &s.input {
                t.push(' ');
                t.push_str(x);
            }
            t
        })
        .collect()
}

// ---------------------------------------------------------------- erase

#[test]
fn erase_uefi_layout() {
    let s = snap("nvme_empty");
    let p = plan(&erase(&s, "/dev/nvme0n1"), &s).unwrap();
    assert_eq!(
        p.table.as_ref().unwrap().new_label.as_deref(),
        Some(ids().disk_guid.as_str())
    );
    let [esp, root] = p.new_partitions.as_slice() else {
        panic!("expected ESP + root, got {:?}", p.new_partitions)
    };
    assert_eq!(
        (esp.role, esp.start, esp.sectors),
        (Role::Esp, 2048, GIB / 512)
    );
    assert_eq!(root.role, Role::Root);
    assert_eq!(root.start, 2048 + GIB / 512);
    // 1000215216 sectors; last usable 1000215182; aligned down to 1 MiB.
    assert_eq!(root.start + root.sectors - 1, 1_000_214_527);
    assert_eq!((root.start + root.sectors) % 2048, 0);
    for np in &p.new_partitions {
        assert_eq!(np.start % 2048, 0, "{np:?} not 1 MiB aligned");
    }
    assert_eq!(root.type_guid, "4f68bce3-e8cd-4db1-96e7-fbcaf984b709");
    let names: Vec<&str> = p.subvolumes.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["@", "@home", "@log", "@pkg", "@snapshots"]);
    let targets: Vec<&str> = p.mounts.iter().map(|m| m.target.as_str()).collect();
    assert_eq!(targets[0], "/mnt");
    assert!(targets.contains(&"/mnt/boot"));
    assert!(targets.contains(&"/mnt/var/cache/pacman/pkg"));
    let esp_vol = p.volume(Role::Esp).unwrap();
    assert_eq!(esp_vol.format.as_ref().unwrap().uuid, "1A2B-3C4D");
    assert!(
        p.describe()
            .iter()
            .any(|l| l.starts_with("ERASE everything on /dev/nvme0n1"))
    );

    let st = steps(&p);
    let progs: Vec<&str> = st.iter().map(|s| s.program.as_str()).collect();
    assert_eq!(&progs[..4], ["wipefs", "sfdisk", "udevadm", "mkfs.vfat"]);
    let StepInput::Text(script) = &st[1].input else {
        panic!("sfdisk without script")
    };
    assert!(script.starts_with("label: gpt\nlabel-id: 11111111-1111-4111-8111-111111111111\n"));
    assert!(script.contains("start=2048, size=2097152, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B"));
    assert!(st.iter().any(|s| {
        s.program == "mkfs.btrfs"
            && s.args
                .contains(&"77777777-7777-4777-8777-777777777777".to_string())
    }));
    assert_eq!(
        st.iter()
            .filter(|s| s.args.starts_with(&["subvolume".into(), "create".into()]))
            .count(),
        5
    );
    // Subvolumes are created before anything is mounted on top.
    let umount = progs.iter().position(|p| *p == "umount").unwrap();
    let first_subvol_mount = st
        .iter()
        .position(|s| s.program == "mount" && s.args.iter().any(|a| a.contains("subvol=/@")))
        .unwrap();
    assert!(umount < first_subvol_mount);
    assert!(st.iter().all(|s| !s.recovery.is_empty()));
}

#[test]
fn erase_bios_gpt_with_bios_boot_partition() {
    let mut s = snap("nvme_empty");
    s.firmware = Firmware::Bios;
    let p = plan(&erase(&s, "/dev/nvme0n1"), &s).unwrap();
    let roles: Vec<(Role, u64, u64)> = p
        .new_partitions
        .iter()
        .map(|n| (n.role, n.start, n.sectors))
        .collect();
    assert_eq!(
        roles[..2],
        [(Role::BiosBoot, 2048, 2048), (Role::Boot, 4096, GIB / 512)]
    );
    assert_eq!(roles[2].0, Role::Root);
    assert!(p.volume(Role::Esp).is_none());
    assert_eq!(
        p.volume(Role::Boot).unwrap().fstype.as_deref(),
        Some("ext4")
    );
    assert!(
        p.mounts
            .iter()
            .any(|m| m.target == "/mnt/boot" && m.fstype == "ext4")
    );
    // Only Erase is supported on BIOS.
    let w = {
        let mut w = windows_inspected();
        w.firmware = Firmware::Bios;
        w
    };
    assert!(matches!(
        plan(&shrink_request(&w), &w),
        Err(Refusal::Firmware(_))
    ));
    let mut m = Request::new(Mode::Manual { root: WIN_C.into() }, ids());
    m.esp = EspChoice::Reuse {
        partuuid: WIN_ESP.into(),
    };
    assert!(matches!(plan(&m, &w), Err(Refusal::Firmware(_))));
}

#[test]
fn erase_encrypted_ext4_with_swapfile() {
    let s = snap("nvme_empty");
    let mut r = erase(&s, "/dev/nvme0n1");
    r.encrypt = true;
    r.filesystem = Filesystem::Ext4;
    r.swap = Swap::File { bytes: 8 * GIB };
    let p = plan(&r, &s).unwrap();
    assert_eq!(p.root_device, "/dev/mapper/cryptroot");
    assert_eq!(
        p.volume(Role::Root).unwrap().fstype.as_deref(),
        Some("crypto_LUKS")
    );
    assert!(p.subvolumes.is_empty());
    let st = steps(&p);
    let luks: Vec<_> = st.iter().filter(|s| s.program == "cryptsetup").collect();
    assert_eq!(luks.len(), 2);
    assert!(luks.iter().all(|s| s.input == StepInput::Passphrase));
    assert!(
        st.iter()
            .any(|s| s.program == "mkfs.ext4" && s.args.last().unwrap() == "/dev/mapper/cryptroot")
    );
    let swap = st.last().unwrap();
    assert_eq!(swap.program, "mkswap");
    assert_eq!(swap.args, ["--file", "--size", "8192M", "/mnt/swapfile"]);
    // Too large a swap file is refused.
    r.swap = Swap::File { bytes: 400 * GIB };
    assert!(matches!(plan(&r, &s), Err(Refusal::InvalidRequest(_))));
}

#[test]
fn erase_refusals() {
    // The live medium.
    let mut s = snap("nvme_empty");
    s.boot_disk = boot_disk(
        "BOOT_IMAGE=/arch/boot/x86_64/vmlinuz-linux archisobasedir=arch archisosearchuuid=2026-12-01-10-00-00-00",
        &s.storage,
    );
    assert_eq!(s.boot_disk.as_deref(), Some("sda"));
    assert_eq!(
        boot_disk("archisolabel=ARCH_202612", &s.storage).as_deref(),
        Some("sda")
    );
    assert!(matches!(
        plan(&erase(&s, "/dev/sda"), &s),
        Err(Refusal::BootDevice { .. })
    ));
    // Read-only disk.
    let mut ro = snap("nvme_empty");
    ro.storage
        .disks
        .iter_mut()
        .for_each(|d| d.dev.read_only = true);
    assert!(matches!(
        plan(&erase(&ro, "/dev/nvme0n1"), &ro),
        Err(Refusal::ReadOnly { .. })
    ));
    // Mounted system disk.
    let m = snap("mounted");
    assert!(matches!(
        plan(&erase(&m, "/dev/sda"), &m),
        Err(Refusal::InUse { .. })
    ));
    // A disk holding an LVM physical volume.
    let l = snap("luks");
    assert!(
        matches!(plan(&erase(&l, "/dev/nvme0n1"), &l), Err(Refusal::ForeignMember { what, .. }) if what == "LVM")
    );
    // Apple disks are never erased, even on a PC.
    let a = snap("apple");
    assert!(matches!(
        plan(&erase(&a, "/dev/nvme0n1"), &a),
        Err(Refusal::AppleProtected { .. })
    ));
    // Unknown disk id.
    let r = Request::new(
        Mode::Erase {
            disk: "wwn:nope".into(),
        },
        ids(),
    );
    assert!(matches!(plan(&r, &s), Err(Refusal::DiskNotFound { .. })));
    // Malformed identifiers.
    let mut bad = erase(&s, "/dev/nvme0n1");
    bad.ids.root_fs_uuid = bad.ids.root_partuuid.clone();
    assert!(matches!(plan(&bad, &s), Err(Refusal::InvalidRequest(_))));
    // Something is already mounted at the target.
    let mut busy = snap("nvme_empty");
    busy.storage.all[0].mountpoints = vec!["/mnt/boot".into()];
    assert!(matches!(
        plan(&erase(&busy, "/dev/nvme0n1"), &busy),
        Err(Refusal::TargetBusy(_))
    ));
}

#[test]
fn erase_bitlocker_disk_warns() {
    let s = snap("bitlocker");
    let p = plan(&erase(&s, "/dev/nvme0n1"), &s).unwrap();
    assert!(p.warnings.iter().any(|w| w.contains("BitLocker")));
    assert_eq!(p.erased.len(), 4);
}

// ---------------------------------------------------------------- alongside

#[test]
fn alongside_free_space_touches_nothing_existing() {
    let s = windows_inspected();
    let spaces = alongside::spaces(&s);
    let free = spaces
        .spaces
        .iter()
        .find(|sp| !sp.shrinks())
        .expect("free space");
    let p = plan(&alongside(&s, free.target.clone()), &s).unwrap();
    assert!(p.shrink.is_none());
    assert_eq!(p.table.as_ref().unwrap().new_label, None);
    let [boot, root] = p.new_partitions.as_slice() else {
        panic!()
    };
    assert_eq!(boot.role, Role::Boot);
    assert_eq!(boot.type_guid, "bc13c2ff-59e6-4262-a352-b275fd6f7172");
    assert_eq!(boot.start, free.start);
    assert_eq!(boot.start % 2048, 0);
    assert_eq!(root.start, boot.start + GIB / 512);
    assert!(root.start + root.sectors - 1 <= free.end);
    // The ESP is mounted, never formatted.
    let esp = p.volume(Role::Esp).unwrap();
    assert!(esp.format.is_none() && !esp.created);
    assert!(
        p.mounts
            .iter()
            .any(|m| m.target == "/mnt/efi" && m.source.ends_with(WIN_ESP))
    );
    for t in all_step_text(&p) {
        for u in WIN_UNTOUCHABLE {
            assert!(!t.contains(u), "step touches {u}: {t}");
        }
        assert!(
            !t.contains("/dev/nvme0n1p"),
            "step names an existing partition: {t}"
        );
        if t.contains(WIN_ESP) {
            assert!(t.contains("/mnt/efi"), "ESP used other than mounting: {t}");
        }
    }
    assert_eq!(p.kept.len(), 4);
}

#[test]
fn alongside_shrink_only_touches_target() {
    let s = windows_inspected();
    let p = plan(&shrink_request(&s), &s).unwrap();
    let sh = p.shrink.as_ref().unwrap();
    assert_eq!((sh.partn, sh.start), (3, 239616));
    assert!(sh.new_sectors < sh.old_sectors);
    assert!(sh.new_bytes >= 110 * GIB, "keeps the minimum plus margin");
    let boot = &p.new_partitions[0];
    assert_eq!(boot.start, sh.start + sh.new_sectors);
    assert_eq!(boot.start % 2048, 0);
    // Rot's partitions end where the NTFS partition used to end (no adjacent free space).
    let root = &p.new_partitions[1];
    assert!(root.start + root.sectors <= sh.start + sh.old_sectors);

    let st = steps(&p);
    let order: Vec<String> = st
        .iter()
        .map(|s| {
            format!(
                "{} {}",
                s.program,
                s.args.first().cloned().unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        order[..5],
        [
            "ntfsresize --no-action",
            "ntfsresize --no-progress-bar",
            "sfdisk --lock",
            "sfdisk --lock",
            "udevadm settle"
        ]
    );
    assert_eq!(st[2].args, ["--lock", "-N", "3", "/dev/nvme0n1"]);
    assert_eq!(
        st[2].input,
        StepInput::Text(format!("start=239616, size={}\n", sh.new_sectors))
    );
    assert!(st[3].args.contains(&"--append".to_string()));
    // Nothing else on the disk is referenced, except mounting the ESP.
    for t in all_step_text(&p) {
        for u in &WIN_UNTOUCHABLE[..] {
            if *u == WIN_C {
                continue;
            }
            assert!(!t.contains(u), "step touches {u}: {t}");
        }
        if t.contains(WIN_ESP) {
            assert!(t.contains("/mnt/efi"));
        }
    }
    // An explicit size that fits is honoured; a misaligned one is refused.
    let mut r = shrink_request(&s);
    r.size = Some(40 * GIB);
    let p40 = plan(&r, &s).unwrap();
    let total: u64 = p40.new_partitions.iter().map(|n| n.sectors * 512).sum();
    assert_eq!(total, 40 * GIB);
    r.size = Some(40 * GIB + 1);
    assert!(matches!(plan(&r, &s), Err(Refusal::InvalidRequest(_))));
}

#[test]
fn alongside_refusals() {
    // Hibernated / dirty / uninspected NTFS.
    for (state, check) in [
        (Some(FsState::Hibernated), "hibernated"),
        (Some(FsState::Dirty("not clean".into())), "dirty"),
        (None, "not inspected"),
    ] {
        let mut s = windows_inspected();
        match state {
            Some(st) => {
                s.inspection.fs.insert("/dev/nvme0n1p3".into(), st);
            }
            None => {
                s.inspection.fs.clear();
            }
        }
        let r = plan(&shrink_request(&s), &s).unwrap_err();
        let ok = match check {
            "hibernated" => matches!(r, Refusal::WindowsHibernated { .. }),
            "dirty" => matches!(r, Refusal::DirtyFilesystem { .. }),
            _ => matches!(r, Refusal::NotInspected { .. }),
        };
        assert!(ok, "{check}: {r:?}");
        assert!(!r.to_string().is_empty());
    }
    // ESP not inspected.
    let mut s = windows_inspected();
    s.inspection.esps.clear();
    assert!(matches!(
        plan(&shrink_request(&s), &s),
        Err(Refusal::NotInspected { .. })
    ));
    // Partition held by the running system.
    let mut s = windows_inspected();
    s.inspection
        .held
        .insert("/dev/nvme0n1p3".into(), "held by dm-0".into());
    assert!(matches!(
        plan(&shrink_request(&s), &s),
        Err(Refusal::InUse { .. })
    ));
    // Mounted.
    let mut s = windows_inspected();
    s.storage.disks[1].parts[2].mountpoints = vec!["/media/win".into()];
    assert!(matches!(
        plan(&shrink_request(&s), &s),
        Err(Refusal::InUse { .. })
    ));
    // MBR disk.
    let mut s = windows_inspected();
    s.storage.disks[1].dev.pttype = Some("dos".into());
    assert!(matches!(
        plan(&shrink_request(&s), &s),
        Err(Refusal::UnsupportedLayout { .. })
    ));
    // Formatting the shared ESP is never allowed.
    let s = windows_inspected();
    let mut r = shrink_request(&s);
    r.esp = EspChoice::Format {
        partuuid: WIN_ESP.into(),
    };
    assert!(matches!(plan(&r, &s), Err(Refusal::InvalidRequest(_))));
    // BitLocker.
    let mut b = snap("bitlocker");
    b.inspection.esps.insert(
        "/dev/nvme0n1p1".into(),
        Ok(EspInfo {
            free: 60 * MIB,
            ..Default::default()
        }),
    );
    let r = alongside(
        &b,
        AlongsideTarget::Shrink {
            partuuid: "7a8b9c0d-0003-4000-8000-000000000003".into(),
        },
    );
    assert!(matches!(plan(&r, &b), Err(Refusal::BitLocker { .. })));
    // LUKS member.
    let mut l = snap("luks");
    l.inspection.esps.insert(
        "/dev/nvme0n1p1".into(),
        Ok(EspInfo {
            free: 60 * MIB,
            ..Default::default()
        }),
    );
    let r = alongside(
        &l,
        AlongsideTarget::Shrink {
            partuuid: "1c2d3e4f-0002-4000-8000-000000000002".into(),
        },
    );
    assert!(matches!(plan(&r, &l), Err(Refusal::ForeignMember { what, .. }) if what == "LUKS"));
    // The spaces listing explains BitLocker instead of offering it.
    let sp = alongside::spaces(&b);
    assert!(
        sp.unusable
            .iter()
            .any(|u| matches!(u.why, Refusal::BitLocker { .. }))
    );
}

// ---------------------------------------------------------------- manual

#[test]
fn manual_refusals_and_plan() {
    let l = snap("luks");
    let esp = EspChoice::Reuse {
        partuuid: "1c2d3e4f-0001-4000-8000-000000000001".into(),
    };
    let mut r = Request::new(
        Mode::Manual {
            root: "1c2d3e4f-0002-4000-8000-000000000002".into(),
        },
        ids(),
    );
    r.esp = esp.clone();
    assert!(matches!(plan(&r, &l), Err(Refusal::ForeignMember { what, .. }) if what == "LUKS"));
    r.mode = Mode::Manual {
        root: "1c2d3e4f-0003-4000-8000-000000000003".into(),
    };
    assert!(matches!(plan(&r, &l), Err(Refusal::ForeignMember { what, .. }) if what == "LVM"));

    let b = snap("bitlocker");
    let mut r = Request::new(
        Mode::Manual {
            root: "7a8b9c0d-0003-4000-8000-000000000003".into(),
        },
        ids(),
    );
    r.esp = EspChoice::Reuse {
        partuuid: "7a8b9c0d-0001-4000-8000-000000000001".into(),
    };
    assert!(matches!(plan(&r, &b), Err(Refusal::BitLocker { .. })));

    let m = snap("mounted");
    let mut r = Request::new(
        Mode::Manual {
            root: "0b9a8c7d-0003-4000-8000-000000000003".into(),
        },
        ids(),
    );
    r.esp = EspChoice::Format {
        partuuid: "0b9a8c7d-0001-4000-8000-000000000001".into(),
    };
    assert!(matches!(plan(&r, &m), Err(Refusal::InUse { .. })));

    // APFS as root is refused.
    let a = snap("apple");
    let mut r = Request::new(
        Mode::Manual {
            root: "e6f7a8b9-0002-4000-8000-000000000002".into(),
        },
        ids(),
    );
    r.esp = EspChoice::Reuse {
        partuuid: "e6f7a8b9-0004-4000-8000-000000000004".into(),
    };
    assert!(matches!(plan(&r, &a), Err(Refusal::AppleProtected { .. })));

    // The 100 MiB Windows ESP is too small to hold kernels.
    let w = windows_inspected();
    let mut r = Request::new(Mode::Manual { root: WIN_C.into() }, ids());
    r.esp = EspChoice::Reuse {
        partuuid: WIN_ESP.into(),
    };
    assert!(matches!(plan(&r, &w), Err(Refusal::TooSmall { .. })));

    // A valid manual plan: the same disk seen from a live system (nothing mounted).
    let mut m = snap("mounted");
    for d in m.storage.all.iter_mut() {
        d.mountpoints.clear();
    }
    m.storage = rot_storage::lsblk::assemble(m.storage.all.clone());
    let root = "0b9a8c7d-0003-4000-8000-000000000003";
    let mut r = Request::new(Mode::Manual { root: root.into() }, ids());
    r.esp = EspChoice::Reuse {
        partuuid: "0b9a8c7d-0001-4000-8000-000000000001".into(),
    };
    let p = plan(&r, &m).unwrap();
    assert!(p.table.is_none() && p.new_partitions.is_empty());
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("ext4 file system; it will be erased"))
    );
    let st = steps(&p);
    assert_eq!(st[0].program, "wipefs");
    assert!(st[0].args.last().unwrap().ends_with(root));
    assert!(
        !st.iter()
            .any(|s| s.program == "sfdisk" || s.program == "mkfs.vfat")
    );
    // The swap partition is kept.
    assert!(p.kept.iter().any(|k| k.contains("/dev/sda2")));
    // Auto ESP is ambiguous for Manual.
    r.esp = EspChoice::Auto;
    assert!(matches!(plan(&r, &m), Err(Refusal::InvalidRequest(_))));
}

// ---------------------------------------------------------------- apple

fn apple_snap() -> Snapshot {
    let mut s = Snapshot::from_lsblk_json(fixture("apple"), Platform::AppleSilicon, Firmware::Uefi)
        .unwrap();
    s.asahi_esp = Some("e6f7a8b9-0004-4000-8000-000000000004".into());
    s
}

#[test]
fn apple_free_never_touches_apfs() {
    let s = apple_snap();
    let r = Request::new(Mode::AppleFree { region_start: None }, ids());
    let p = plan(&r, &s).unwrap();
    let [root] = p.new_partitions.as_slice() else {
        panic!()
    };
    assert_eq!(root.type_guid, "b921b045-1df0-41c3-af44-4c6f280d3fae");
    assert_eq!(root.start % 256, 0, "1 MiB alignment with 4 KiB sectors");
    assert!(root.start > 66319366 + 128000 - 1);
    let rec = &s.storage.disks[0].parts[4];
    assert!(root.start + root.sectors <= rec.start512.unwrap() / 8);
    assert!(
        p.mounts.iter().any(|m| m.target == "/mnt/boot"
            && m.source.ends_with("e6f7a8b9-0004-4000-8000-000000000004"))
    );
    for t in all_step_text(&p) {
        for n in [1, 2, 3, 5] {
            let u = format!("e6f7a8b9-000{n}-4000-8000-00000000000{n}");
            assert!(!t.contains(&u), "step touches Apple partition {u}: {t}");
        }
    }
    // Other modes are refused on Apple Silicon.
    let e = Request::new(
        Mode::Erase {
            disk: disk_id(&s, "/dev/nvme0n1"),
        },
        ids(),
    );
    assert!(matches!(plan(&e, &s), Err(Refusal::Platform(_))));
    let mut f = r.clone();
    f.esp = EspChoice::Format {
        partuuid: "e6f7a8b9-0004-4000-8000-000000000004".into(),
    };
    assert!(matches!(plan(&f, &s), Err(Refusal::InvalidRequest(_))));
    // AppleFree on a PC is refused.
    let pc = snap("apple");
    assert!(matches!(plan(&r, &pc), Err(Refusal::Platform(_))));
    // No Asahi ESP reported.
    let mut none = apple_snap();
    none.asahi_esp = None;
    assert!(matches!(plan(&r, &none), Err(Refusal::Platform(_))));
}

// ---------------------------------------------------------------- digest

#[test]
fn digest_is_stable_and_binds_identity_and_request() {
    let s = windows_inspected();
    let r = shrink_request(&s);
    let p = plan(&r, &s).unwrap();
    let d = p.digest();
    assert_eq!(d.len(), 64);
    assert!(
        d.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert_eq!(d, plan(&r, &windows_inspected()).unwrap().digest());
    // Pinned: guards against nondeterminism across runs and accidental
    // changes to the canonical form (update deliberately when the plan schema changes).
    assert_eq!(d, PINNED_DIGEST);

    let mutations: Vec<(&str, Mutation<Plan>)> = vec![
        ("wwn", Box::new(|p| p.disks[0].wwn = Some("eui.0".into()))),
        ("serial", Box::new(|p| p.disks[0].serial = Some("X".into()))),
        ("ptuuid", Box::new(|p| p.disks[0].ptuuid = None)),
        ("size", Box::new(|p| p.disks[0].size += 512)),
        ("log_sec", Box::new(|p| p.disks[0].log_sec = 4096)),
        ("phy_sec", Box::new(|p| p.disks[0].phy_sec = 4096)),
        ("model", Box::new(|p| p.disks[0].model = None)),
        (
            "partition",
            Box::new(|p| p.disks[0].partitions[3].size -= 512),
        ),
        (
            "mount",
            Box::new(|p| p.disks[0].partitions[0].in_use.push("x".into())),
        ),
    ];
    for (what, m) in mutations {
        let mut q = p.clone();
        m(&mut q);
        assert_ne!(q.digest(), d, "digest ignores {what}");
    }
    let requests: Vec<(&str, Mutation<Request>)> = vec![
        ("filesystem", Box::new(|r| r.filesystem = Filesystem::Xfs)),
        ("encrypt", Box::new(|r| r.encrypt = true)),
        ("swap", Box::new(|r| r.swap = Swap::None)),
        ("size", Box::new(|r| r.size = Some(40 * GIB))),
        ("target", Box::new(|r| r.target = "/target".into())),
        (
            "ids",
            Box::new(|r| r.ids.root_fs_uuid = "99999999-9999-4999-8999-999999999999".into()),
        ),
    ];
    for (what, m) in requests {
        let mut q = r.clone();
        m(&mut q);
        assert_ne!(
            plan(&q, &s).unwrap().digest(),
            d,
            "digest ignores request {what}"
        );
    }
}

type Mutation<T> = Box<dyn Fn(&mut T)>;

const PINNED_DIGEST: &str = "f80a4bd7523b82a602dffbde9ffc1e10c477adcdcf9c1305a800f984441a99df";

// ---------------------------------------------------------------- revalidation

#[test]
fn revalidation() {
    let s = windows_inspected();
    let p = plan(&shrink_request(&s), &s).unwrap();
    assert_eq!(revalidate(&p, &windows_inspected()), Ok(()));

    let mut serial = windows_inspected();
    serial.storage.disks[1].dev.serial = Some("OTHER".into());
    assert!(
        matches!(revalidate(&p, &serial), Err(Refusal::Changed { detail, .. }) if detail.contains("serial"))
    );

    let mut pt = windows_inspected();
    pt.storage.disks[1].dev.ptuuid = Some("00000000-0000-4000-8000-000000000000".into());
    assert!(
        matches!(revalidate(&p, &pt), Err(Refusal::Changed { detail, .. }) if detail.contains("partition table UUID"))
    );

    let mut mounted = windows_inspected();
    mounted.storage.disks[1].parts[3].mountpoints = vec!["/media/recovery".into()];
    assert!(
        matches!(revalidate(&p, &mounted), Err(Refusal::Changed { detail, .. }) if detail.contains("/media/recovery"))
    );

    // Inspection changed so the recomputed plan differs (NTFS minimum grew).
    let mut grew = windows_inspected();
    grew.inspection.fs.insert(
        "/dev/nvme0n1p3".into(),
        FsState::Shrinkable { min: 120 * GIB },
    );
    assert!(matches!(
        revalidate(&p, &grew),
        Err(Refusal::Changed { .. })
    ));

    // Became hibernated: the recomputed plan is refused.
    let mut hib = windows_inspected();
    hib.inspection
        .fs
        .insert("/dev/nvme0n1p3".into(), FsState::Hibernated);
    assert!(matches!(
        revalidate(&p, &hib),
        Err(Refusal::WindowsHibernated { .. })
    ));
}

// ---------------------------------------------------------------- execution

struct Recorder {
    calls: RefCell<Vec<String>>,
    fail_at: Option<usize>,
}

impl Runner for Recorder {
    fn run(
        &self,
        step: &Step,
        cmd: Cmd,
        _cancel: &CancelToken,
        on_line: &mut dyn FnMut(Stream, &str),
    ) -> anyhow::Result<Outcome> {
        let n = self.calls.borrow().len();
        self.calls.borrow_mut().push(cmd.display());
        on_line(Stream::Stdout, &format!("ran {}", step.program));
        Ok(Outcome {
            success: self.fail_at != Some(n),
            detail: "exit status 1".into(),
        })
    }
}

fn fake_resolve(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from("/nonexistent/bin").join(name))
}

#[test]
fn execute_guards_and_logs() {
    let s = snap("nvme_empty");
    let mut r = erase(&s, "/dev/nvme0n1");
    r.encrypt = true;
    let p = plan(&r, &s).unwrap();
    let digest = p.digest();
    let fresh = || Ok(snap("nvme_empty"));
    let n_steps = steps(&p).len();

    // Wrong digest: nothing runs.
    let rec = Recorder {
        calls: RefCell::new(Vec::new()),
        fail_at: None,
    };
    let mut log = Vec::new();
    let mut ex = Executor::new(&fresh, &rec, &mut log);
    ex.resolve = &fake_resolve;
    assert!(matches!(
        execute(&p, "00", &ex),
        Err(ExecError::Refused(Refusal::DigestMismatch { .. }))
    ));
    assert!(rec.calls.borrow().is_empty());

    // Dry run: JSON lines, nothing runs.
    ex.dry_run = true;
    let rep = execute(&p, &digest, &ex).unwrap();
    assert!(rep.dry_run && rep.steps == n_steps);
    drop(ex);
    assert!(rec.calls.borrow().is_empty());
    let lines: Vec<serde_json::Value> = String::from_utf8(log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["event"], "plan");
    assert_eq!(
        lines.iter().filter(|l| l["event"] == "dry-run").count(),
        n_steps
    );
    assert!(lines.iter().any(|l| l["stdin"] == "<passphrase>"));

    // Missing passphrase: refused before the first command.
    let mut log = Vec::new();
    let mut ex = Executor::new(&fresh, &rec, &mut log);
    ex.resolve = &fake_resolve;
    assert!(matches!(
        execute(&p, &digest, &ex),
        Err(ExecError::Prepare(_))
    ));
    assert!(rec.calls.borrow().is_empty());

    // Failure at step 3 stops there with its recovery note; the passphrase never reaches the log.
    let failing = Recorder {
        calls: RefCell::new(Vec::new()),
        fail_at: Some(3),
    };
    let mut log = Vec::new();
    let mut ex = Executor::new(&fresh, &failing, &mut log);
    ex.resolve = &fake_resolve;
    ex.passphrase = Some(Secret::new("correct horse battery".into()));
    let err = execute(&p, &digest, &ex).unwrap_err();
    drop(ex);
    let ExecError::StepFailed {
        index, recovery, ..
    } = err
    else {
        panic!("{err:?}")
    };
    assert_eq!(index, 3);
    assert!(recovery.contains("plan"));
    assert_eq!(failing.calls.borrow().len(), 4);
    let text = String::from_utf8(log).unwrap();
    assert!(!text.contains("correct horse"));
    assert!(text.contains("\"step-failed\""));

    // Full run.
    let ok = Recorder {
        calls: RefCell::new(Vec::new()),
        fail_at: None,
    };
    let mut log = Vec::new();
    let mut ex = Executor::new(&fresh, &ok, &mut log);
    ex.resolve = &fake_resolve;
    ex.passphrase = Some(Secret::new("correct horse battery".into()));
    assert_eq!(execute(&p, &digest, &ex).unwrap().steps, n_steps);
    assert_eq!(ok.calls.borrow().len(), n_steps);

    // Revalidation failure: nothing runs.
    let changed = || {
        let mut s = snap("nvme_empty");
        s.storage.disks[1].dev.serial = Some("SWAPPED".into());
        Ok(s)
    };
    let none = Recorder {
        calls: RefCell::new(Vec::new()),
        fail_at: None,
    };
    let mut log = Vec::new();
    let mut ex = Executor::new(&changed, &none, &mut log);
    ex.resolve = &fake_resolve;
    ex.passphrase = Some(Secret::new("x".into()));
    assert!(matches!(
        execute(&p, &digest, &ex),
        Err(ExecError::Refused(Refusal::Changed { .. }))
    ));
    assert!(none.calls.borrow().is_empty());
}

// ---------------------------------------------------------------- receipt

#[test]
fn receipt_round_trip_and_ownership() {
    let s = windows_inspected();
    let p = plan(&shrink_request(&s), &s).unwrap();
    let mut rc = Receipt::from_plan(&p, "0.1.0", "2026-12-08T12:00:00Z");
    rc.esp.as_mut().unwrap().paths_written = vec!["/EFI/rot/systemd-bootx64.efi".into()];
    rc.boot_entries = vec!["rot.conf".into()];
    rc.packages = vec!["base".into(), "linux".into()];
    let text = rc.to_toml().unwrap();
    assert!(text.contains("schema = 1"));
    assert_eq!(Receipt::from_toml(&text).unwrap(), rc);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("receipt-test");
    let path = dir.join("receipt.toml");
    rc.save(&path).unwrap();
    assert_eq!(Receipt::load(&path).unwrap(), rc);
    assert!(Receipt::from_toml(&text.replace("schema = 1", "schema = 2")).is_err());

    // After installation: the boot partition exists as vfat, but the partition
    // with root's PARTUUID reports ext4 instead of btrfs.
    let mut after = windows_inspected();
    let disk = &mut after.storage.disks[1];
    let mk = |uuid: &str, fstype: &str, n: u32| rot_storage::lsblk::BlockDev {
        name: format!("nvme0n1p{n}"),
        kname: format!("nvme0n1p{n}"),
        path: format!("/dev/nvme0n1p{n}"),
        kind: "part".into(),
        partuuid: Some(uuid.into()),
        fstype: Some(fstype.into()),
        partn: Some(n),
        ..Default::default()
    };
    disk.parts.push(mk(&ids().boot_partuuid, "vfat", 5));
    disk.parts.push(mk(&ids().root_partuuid, "ext4", 6));
    let owned = ownership_check(&rc, &after);
    let parts: Vec<(Role, bool)> = owned
        .iter()
        .filter_map(|o| match o {
            OwnedResource::Partition {
                role,
                created_by_rot,
                ..
            } => Some((*role, *created_by_rot)),
            _ => None,
        })
        .collect();
    assert_eq!(parts, [(Role::Esp, false), (Role::Boot, true)]);
    assert!(
        owned
            .iter()
            .any(|o| matches!(o, OwnedResource::EspPaths { paths, .. } if paths.len() == 1))
    );

    // With nothing confirmed, nothing is owned.
    assert!(ownership_check(&rc, &snap("nvme_empty")).is_empty());
}
