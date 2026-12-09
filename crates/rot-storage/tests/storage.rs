//! Planning, digests, revalidation, steps, execution and receipts against
//! fixture lsblk output. Nothing here touches the host.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // tests

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use rot_storage::discover::boot_disk;
use rot_storage::execute::{ExecError, Outcome, Runner};
use rot_storage::inspect::{EspInfo, FsState};
use rot_storage::lsblk::BlockDev;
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
    assert!(
        luks.iter()
            .all(|s| s.input == StepInput::Secret("luks".into()))
    );
    // Kernels on the ESP: the default (argon2id) key slot.
    assert!(!luks[0].args.iter().any(|a| a == "--pbkdf"));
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
    assert_eq!(esp.device, "/dev/nvme0n1p1");
    assert!(
        p.mounts
            .iter()
            .any(|m| m.target == "/mnt/efi" && m.source == "/dev/nvme0n1p1")
    );
    assert_eq!(p.boot, BootLocation::Xbootldr);
    for t in all_step_text(&p) {
        for u in WIN_UNTOUCHABLE {
            assert!(!t.contains(u), "step touches {u}: {t}");
        }
        if t.contains("/dev/nvme0n1p") {
            assert!(
                t.contains("/dev/nvme0n1p1 /mnt/efi"),
                "existing partition used other than mounting the ESP: {t}"
            );
        }
    }
    // The ESP mount verifies the partition (and its disk) right before it runs.
    let mount = steps(&p)
        .into_iter()
        .find(|s| s.program == "mount" && s.args.contains(&"/dev/nvme0n1p1".to_string()))
        .unwrap();
    assert!(matches!(&mount.checks[..], [DeviceCheck::Partition(c)]
        if c.partuuid == WIN_ESP && c.partn == 1 && c.disk.kname == "nvme0n1"));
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
    // The shrink steps use the kernel path and verify that partition first.
    for s in &st[..3] {
        let [DeviceCheck::Partition(c)] = &s.checks[..] else {
            panic!("{s:?} is not verified")
        };
        assert_eq!(
            (c.path.as_str(), c.partuuid.as_str()),
            ("/dev/nvme0n1p3", WIN_C)
        );
        assert_eq!(
            c.disk.ptuuid.as_deref(),
            Some("5f0e7c2a-1b3d-4e5f-8a9b-0c1d2e3f4a5b")
        );
    }
    assert_eq!(st[0].args.last().unwrap(), "/dev/nvme0n1p3");
    assert!(matches!(&st[3].checks[..], [DeviceCheck::Disk(d)] if d.ptuuid.is_some()));
    // Nothing else on the disk is referenced, except mounting the ESP.
    for t in all_step_text(&p) {
        for u in &WIN_UNTOUCHABLE[..] {
            if *u == WIN_C {
                continue;
            }
            assert!(!t.contains(u), "step touches {u}: {t}");
        }
        for n in [2, 4] {
            assert!(!t.contains(&format!("/dev/nvme0n1p{n}")), "{t}");
        }
        if t.contains("/dev/nvme0n1p1") {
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
    // A reused ESP must have been inspected.
    assert!(matches!(plan(&r, &m), Err(Refusal::NotInspected { .. })));
    m.inspection.esps.insert(
        "/dev/sda1".into(),
        Ok(EspInfo {
            free: 400 * MIB,
            ..Default::default()
        }),
    );
    let p = plan(&r, &m).unwrap();
    assert!(p.table.is_none() && p.new_partitions.is_empty());
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("ext4 file system; it will be erased"))
    );
    let st = steps(&p);
    assert_eq!(st[0].program, "wipefs");
    assert_eq!(st[0].args.last().unwrap(), "/dev/sda3");
    assert!(matches!(&st[0].checks[..], [DeviceCheck::Partition(c)] if c.partuuid == root));
    assert!(
        !st.iter()
            .any(|s| s.program == "sfdisk" || s.program == "mkfs.vfat")
    );
    // The swap partition is kept.
    assert!(p.kept.iter().any(|k| k.contains("/dev/sda2")));
    // Kernels on an encrypted root (RootFs): GRUB unlocks it, which needs a
    // PBKDF2 key slot.
    let mut enc = r.clone();
    enc.encrypt = true;
    let pe = plan(&enc, &m).unwrap();
    assert_eq!(pe.boot, BootLocation::RootFs);
    let lf = steps(&pe)
        .into_iter()
        .find(|s| s.args.first().map(String::as_str) == Some("luksFormat"))
        .unwrap();
    assert!(lf.args.windows(2).any(|w| w == ["--pbkdf", "pbkdf2"]));
    // Auto ESP is ambiguous for Manual.
    r.esp = EspChoice::Auto;
    assert!(matches!(plan(&r, &m), Err(Refusal::InvalidRequest(_))));
}

// ---------------------------------------------------------------- apple

fn apple_snap() -> Snapshot {
    let mut s = Snapshot::from_lsblk_json(fixture("apple"), Platform::AppleSilicon, Firmware::Uefi)
        .unwrap();
    s.asahi_esp = Some("e6f7a8b9-0004-4000-8000-000000000004".into());
    // What the Asahi installer leaves on the ESP it made for this OS.
    s.inspection.esps.insert(
        "/dev/nvme0n1p4".into(),
        Ok(EspInfo {
            free: 450 * MIB,
            efi_dirs: vec!["BOOT".into()],
            ..Default::default()
        }),
    );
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
        p.mounts
            .iter()
            .any(|m| m.target == "/mnt/boot" && m.source == "/dev/nvme0n1p4")
    );
    assert_eq!(p.boot, BootLocation::Esp);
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

const PINNED_DIGEST: &str = "83f4747e2f45c75ce161e17855633ca276be4380ed6f4ce874ce9896c670df7e";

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

impl Recorder {
    fn new(fail_at: Option<usize>) -> Recorder {
        Recorder {
            calls: RefCell::new(Vec::new()),
            fail_at,
        }
    }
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

/// What an unchanged machine reports for a check.
fn honest_probe(c: &DeviceCheck) -> DeviceProbe {
    let disk = |d: &DiskCheck| BlockDev {
        name: d.kname.clone(),
        kname: d.kname.clone(),
        path: d.path.clone(),
        kind: "disk".into(),
        size: d.size,
        wwn: d.wwn.clone(),
        serial: d.serial.clone(),
        model: d.model.clone(),
        log_sec: d.log_sec,
        ..Default::default()
    };
    let pt = |d: &DiskCheck| -> BTreeMap<String, String> {
        d.ptuuid
            .iter()
            .map(|u| ("PTUUID".to_string(), u.clone()))
            .collect()
    };
    match c {
        DeviceCheck::Disk(d) => DeviceProbe {
            path_devno: Some("259:0".into()),
            sysfs_devno: Some("259:0".into()),
            disk: Some(disk(d)),
            disk_blkid: pt(d),
            ..Default::default()
        },
        DeviceCheck::Partition(p) => DeviceProbe {
            path_devno: Some("259:3".into()),
            sysfs_devno: Some("259:3".into()),
            partition: Some(p.partn),
            parent_kname: Some(p.disk.kname.clone()),
            parent_devno: Some("259:0".into()),
            blkid: [
                ("PART_ENTRY_UUID", p.partuuid.clone()),
                ("PART_ENTRY_DISK", "259:0".into()),
                ("PART_ENTRY_NUMBER", p.partn.to_string()),
                ("PART_ENTRY_OFFSET", p.start512.to_string()),
                ("PART_ENTRY_SIZE", (p.size / 512).to_string()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
            disk: Some(disk(&p.disk)),
            disk_blkid: pt(&p.disk),
        },
    }
}

fn honest(c: &DeviceCheck, _: &CancelToken) -> anyhow::Result<DeviceProbe> {
    Ok(honest_probe(c))
}

fn as_root() -> bool {
    true
}

fn not_root() -> bool {
    false
}

type Rediscover = dyn Fn() -> anyhow::Result<Snapshot>;

fn executor<'a>(
    fresh: &'a Rediscover,
    runner: &'a dyn Runner,
    log: &'a mut Vec<u8>,
) -> Executor<'a> {
    let mut ex = Executor::new(runner, log);
    ex.rediscover = Some(fresh);
    ex.resolve = &fake_resolve;
    ex.probe = &honest;
    ex.is_root = &as_root;
    ex
}

fn log_lines(log: Vec<u8>) -> Vec<serde_json::Value> {
    String::from_utf8(log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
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
    let rec = Recorder::new(None);
    let mut log = Vec::new();
    let ex = executor(&fresh, &rec, &mut log);
    assert!(matches!(
        execute(&p, "00", &ex),
        Err(ExecError::Refused(Refusal::DigestMismatch { .. }))
    ));
    drop(ex);

    // Dry run (allowed without root): JSON lines, nothing runs.
    let mut log = Vec::new();
    let mut ex = executor(&fresh, &rec, &mut log);
    ex.is_root = &not_root;
    ex.dry_run = true;
    let rep = execute(&p, &digest, &ex).unwrap();
    assert!(rep.dry_run && rep.steps == n_steps);
    assert_eq!(rep.digest.as_deref(), Some(digest.as_str()));
    drop(ex);
    assert!(rec.calls.borrow().is_empty());
    let lines = log_lines(log);
    assert_eq!(lines[0]["event"], "plan");
    assert_eq!(
        lines.iter().filter(|l| l["event"] == "dry-run").count(),
        n_steps
    );
    assert!(lines.iter().any(|l| l["stdin"] == "<secret:luks>"));

    // Not root: refused before anything, with a clear error.
    let mut log = Vec::new();
    let mut ex = executor(&fresh, &rec, &mut log);
    ex.is_root = &not_root;
    ex.secret(LUKS_SECRET, Secret::new("x".into()));
    let err = execute(&p, &digest, &ex).unwrap_err();
    assert!(matches!(err, ExecError::NotRoot), "{err:?}");
    assert!(err.to_string().contains("root"));
    drop(ex);
    assert!(rec.calls.borrow().is_empty());

    // Missing secret: refused before the first command.
    let mut log = Vec::new();
    let ex = executor(&fresh, &rec, &mut log);
    assert!(matches!(
        execute(&p, &digest, &ex),
        Err(ExecError::Prepare(m)) if m.contains("`luks`")
    ));
    drop(ex);
    assert!(rec.calls.borrow().is_empty());

    // Failure at step 3 stops there with its recovery note; the passphrase never reaches the log.
    let failing = Recorder::new(Some(3));
    let mut log = Vec::new();
    let mut ex = executor(&fresh, &failing, &mut log);
    ex.secret(LUKS_SECRET, Secret::new("correct horse battery".into()));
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
    assert!(text.contains("\"verified\""));

    // Full run.
    let ok = Recorder::new(None);
    let mut log = Vec::new();
    let mut ex = executor(&fresh, &ok, &mut log);
    ex.secret(LUKS_SECRET, Secret::new("correct horse battery".into()));
    let rep = execute(&p, &digest, &ex).unwrap();
    assert_eq!((rep.steps, rep.phase.as_str()), (n_steps, "storage"));
    drop(ex);
    assert_eq!(ok.calls.borrow().len(), n_steps);
    assert!(
        ok.calls
            .borrow()
            .iter()
            .all(|c| !c.contains("correct horse") && !c.contains("sudo"))
    );

    // Revalidation failure: nothing runs.
    let changed = || {
        let mut s = snap("nvme_empty");
        s.storage.disks[1].dev.serial = Some("SWAPPED".into());
        Ok(s)
    };
    let none = Recorder::new(None);
    let mut log = Vec::new();
    let mut ex = executor(&changed, &none, &mut log);
    ex.secret(LUKS_SECRET, Secret::new("x".into()));
    assert!(matches!(
        execute(&p, &digest, &ex),
        Err(ExecError::Refused(Refusal::Changed { .. }))
    ));
    drop(ex);
    assert!(none.calls.borrow().is_empty());
}

#[test]
fn run_steps_for_later_phases() {
    let fresh = || Ok(snap("nvme_empty"));
    let w = write_file_step("/mnt/etc/hostname", "rot\n", 0o644);
    assert_eq!(w.program, "install");
    assert_eq!(
        w.args,
        ["-D", "-m", "0644", "/dev/stdin", "/mnt/etc/hostname"]
    );
    assert_eq!(w.input, StepInput::Text("rot\n".into()));
    let pw = Step::new(
        "Set the password",
        "arch-chroot",
        ["/mnt", "chpasswd"],
        "Set it again later with passwd.",
    )
    .secret("user");
    let list = vec![w.clone(), pw];

    // A missing secret is refused before anything runs.
    let rec = Recorder::new(None);
    let mut log = Vec::new();
    let ex = executor(&fresh, &rec, &mut log);
    assert!(matches!(
        run_steps("configure", &list, &ex),
        Err(ExecError::Prepare(_))
    ));
    drop(ex);
    assert!(rec.calls.borrow().is_empty());

    // With the secret: both run; the secret shows only as its name.
    let mut log = Vec::new();
    let mut ex = executor(&fresh, &rec, &mut log);
    ex.secret("user", Secret::new("hunter2-secret".into()));
    let rep = run_steps("configure", &list, &ex).unwrap();
    assert_eq!(
        (rep.phase.as_str(), rep.steps, rep.digest),
        ("configure", 2, None)
    );
    drop(ex);
    assert_eq!(rec.calls.borrow().len(), 2);
    assert!(
        rec.calls
            .borrow()
            .iter()
            .all(|c| !c.contains("hunter2-secret"))
    );
    let text = String::from_utf8(log.clone()).unwrap();
    assert!(!text.contains("hunter2-secret"));
    let lines = log_lines(log);
    assert_eq!(lines[0]["event"], "phase");
    assert!(lines.iter().all(|l| l["phase"] == "configure"));
    assert!(lines.iter().any(|l| l["stdin"] == "<secret:user>"));

    // Cancelled: stops before the first step, with its recovery note.
    let rec = Recorder::new(None);
    let mut log = Vec::new();
    let ex = executor(&fresh, &rec, &mut log);
    ex.cancel.cancel();
    assert!(matches!(
        run_steps("configure", &[w], &ex),
        Err(ExecError::StepFailed { index: 0, .. })
    ));
    drop(ex);
    assert!(rec.calls.borrow().is_empty());
}

// ---------------------------------------------------------------- finding 1: cloned disks

/// The Windows fixture with an extra (cloned) device carrying `partuuid`:
/// the live USB stick's second partition.
fn windows_with_clone_of(partuuid: &str) -> Snapshot {
    let json = fixture("windows").replace("6d1a2b3c-02", partuuid);
    let mut s = Snapshot::from_lsblk_json(&json, Platform::Pc, Firmware::Uefi).unwrap();
    s.inspection = windows_inspected().inspection;
    s
}

fn free_target(s: &Snapshot) -> AlongsideTarget {
    alongside::spaces(s)
        .spaces
        .iter()
        .find(|sp| !sp.shrinks())
        .unwrap()
        .target
        .clone()
}

#[test]
fn duplicate_partuuids_are_refused() {
    let w = windows_inspected();
    let mut manual = Request::new(Mode::Manual { root: WIN_C.into() }, ids());
    manual.esp = EspChoice::Reuse {
        partuuid: WIN_ESP.into(),
    };
    for (dup, req) in [
        (WIN_C, shrink_request(&w)),
        (WIN_ESP, alongside(&w, free_target(&w))),
        (WIN_C, manual),
    ] {
        let s = windows_with_clone_of(dup);
        assert_eq!(s.storage.partuuid_devices(dup).len(), 2);
        assert!(s.storage.by_partuuid(dup).is_none());
        let r = plan(&req, &s).unwrap_err();
        assert!(
            matches!(&r, Refusal::DuplicatePartuuid { partuuid, devices } if partuuid == dup && devices.contains("/dev/sda2")),
            "{r:?}"
        );
    }
}

#[test]
fn new_ids_must_not_exist() {
    let s = windows_inspected();
    let free = free_target(&s);
    assert!(plan(&alongside(&s, free.clone()), &s).is_ok());
    let mutations: Vec<Mutation<Ids>> = vec![
        // An existing PARTUUID as the new root PARTUUID.
        Box::new(|i| i.root_partuuid = "a1b2c3d4-0002-4000-8000-000000000002".into()),
        // The disk's partition-table UUID as the new LUKS UUID.
        Box::new(|i| i.luks_uuid = "5f0e7c2a-1b3d-4e5f-8a9b-0c1d2e3f4a5b".into()),
        // The Windows ESP's FAT volume id as Rot's boot volume id.
        Box::new(|i| i.boot_volid = "5A3C1F2E".into()),
        // Unused by this mode, still refused.
        Box::new(|i| i.bios_boot_partuuid = WIN_C.into()),
    ];
    for m in mutations {
        let mut r = alongside(&s, free.clone());
        m(&mut r.ids);
        let res = plan(&r, &s);
        assert!(matches!(res, Err(Refusal::IdCollision { .. })), "{res:?}");
    }
}

#[test]
fn revalidation_refuses_a_clone_attached_after_review() {
    let s = windows_inspected();
    let p = plan(&shrink_request(&s), &s).unwrap();
    assert_eq!(p.referenced_partuuids(), [WIN_ESP, WIN_C]);
    // The clone is on a disk the plan does not touch.
    let fresh = windows_with_clone_of(WIN_C);
    let r = revalidate(&p, &fresh);
    assert!(
        matches!(&r, Err(Refusal::Changed { what, detail }) if what.contains(WIN_C) && detail.contains("/dev/sda2")),
        "{r:?}"
    );
}

#[test]
fn device_verification_compares_everything() {
    let s = windows_inspected();
    let p = plan(&shrink_request(&s), &s).unwrap();
    let c = DeviceCheck::Partition(p.shrink.as_ref().unwrap().check.clone());
    assert_eq!(verify_device(&c, &honest_probe(&c)), Ok(()));
    let set = |k: &'static str, v: &'static str| -> Mutation<DeviceProbe> {
        Box::new(move |p| {
            p.blkid.insert(k.into(), v.into());
        })
    };
    let mutations: Vec<(&str, Mutation<DeviceProbe>)> = vec![
        (
            "partuuid",
            set("PART_ENTRY_UUID", "a1b2c3d4-0004-4000-8000-000000000004"),
        ),
        ("entry number", set("PART_ENTRY_NUMBER", "4")),
        ("start", set("PART_ENTRY_OFFSET", "2048")),
        ("size", set("PART_ENTRY_SIZE", "2048")),
        ("entry disk", set("PART_ENTRY_DISK", "8:0")),
        ("unreadable", Box::new(|p| p.blkid.clear())),
        ("parent", Box::new(|p| p.parent_kname = Some("sda".into()))),
        ("node", Box::new(|p| p.path_devno = Some("8:2".into()))),
        ("number", Box::new(|p| p.partition = Some(4))),
        (
            "serial",
            Box::new(|p| p.disk.as_mut().unwrap().serial = Some("CLONE".into())),
        ),
        (
            "disk size",
            Box::new(|p| p.disk.as_mut().unwrap().size += 512),
        ),
        (
            "ptuuid",
            Box::new(|p| {
                p.disk_blkid.insert(
                    "PTUUID".into(),
                    "00000000-0000-4000-8000-000000000000".into(),
                );
            }),
        ),
        ("no disk", Box::new(|p| p.disk = None)),
    ];
    for (what, m) in mutations {
        let mut probe = honest_probe(&c);
        m(&mut probe);
        assert!(
            matches!(
                verify_device(&c, &probe),
                Err(Refusal::DeviceChanged { .. })
            ),
            "verification ignores {what}"
        );
    }

    // In execution: a device that changed after revalidation stops the run
    // before its step; nothing is written.
    fn liar(c: &DeviceCheck, _: &CancelToken) -> anyhow::Result<DeviceProbe> {
        let mut p = honest_probe(c);
        p.blkid.insert(
            "PART_ENTRY_UUID".into(),
            "ffffffff-0000-4000-8000-000000000000".into(),
        );
        Ok(p)
    }
    let fresh = || Ok(windows_inspected());
    let rec = Recorder::new(None);
    let mut log = Vec::new();
    let mut ex = executor(&fresh, &rec, &mut log);
    ex.probe = &liar;
    let err = execute(&p, &p.digest(), &ex).unwrap_err();
    drop(ex);
    assert!(
        matches!(&err, ExecError::StepFailed { index: 0, detail, .. } if detail.contains("device check failed")),
        "{err:?}"
    );
    assert!(rec.calls.borrow().is_empty());
}

// ---------------------------------------------------------------- finding 2: reused ESPs

fn manual_snap(esp: Option<EspInfo>) -> (Snapshot, Request) {
    let mut m = snap("mounted");
    for d in m.storage.all.iter_mut() {
        d.mountpoints.clear();
    }
    m.storage = rot_storage::lsblk::assemble(m.storage.all.clone());
    if let Some(info) = esp {
        m.inspection.esps.insert("/dev/sda1".into(), Ok(info));
    }
    let mut r = Request::new(
        Mode::Manual {
            root: "0b9a8c7d-0003-4000-8000-000000000003".into(),
        },
        ids(),
    );
    r.esp = EspChoice::Reuse {
        partuuid: "0b9a8c7d-0001-4000-8000-000000000001".into(),
    };
    (m, r)
}

fn no_kernels_on_esp(p: &Plan) {
    assert_eq!(p.boot, BootLocation::RootFs);
    assert!(p.mounts.iter().any(|m| m.target == "/mnt/efi"));
    assert!(!p.mounts.iter().any(|m| m.target == "/mnt/boot"));
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("/boot on the root file system") && w.contains("boot loader must"))
    );
}

#[test]
fn reused_esps_never_hold_kernels() {
    // Shared with Windows: mounted at /efi, kernels stay on the root file system.
    let shared = EspInfo {
        free: 100 * MIB,
        windows: true,
        efi_dirs: vec!["Boot".into(), "Microsoft".into()],
        ..Default::default()
    };
    assert!(shared.shared());
    let (m, r) = manual_snap(Some(shared.clone()));
    let p = plan(&r, &m).unwrap();
    no_kernels_on_esp(&p);
    assert!(
        p.warnings
            .iter()
            .any(|w| w.contains("shared with other systems"))
    );
    // Even an empty ESP Rot did not create.
    let (m, r) = manual_snap(Some(EspInfo {
        free: 100 * MIB,
        ..Default::default()
    }));
    no_kernels_on_esp(&plan(&r, &m).unwrap());
    // Shared-ESP checks: inspected, no EFI/rot, enough free space.
    for info in [
        None,
        Some(EspInfo {
            rot: true,
            free: 100 * MIB,
            ..Default::default()
        }),
        Some(EspInfo {
            free: MIB,
            ..shared.clone()
        }),
    ] {
        let (m, r) = manual_snap(info);
        let res = plan(&r, &m);
        assert!(
            matches!(res, Err(Refusal::NotInspected { .. } | Refusal::Esp { .. })),
            "{res:?}"
        );
    }
    // A Rot-created ESP (Erase) holds the kernels.
    let s = snap("nvme_empty");
    let e = plan(&erase(&s, "/dev/nvme0n1"), &s).unwrap();
    assert_eq!(e.boot, BootLocation::Esp);
    assert!(e.mounts.iter().any(|m| m.target == "/mnt/boot"));

    // Apple: the Asahi ESP holds kernels only while no other system uses it.
    let mut a = apple_snap();
    a.inspection.esps.insert(
        "/dev/nvme0n1p4".into(),
        Ok(EspInfo {
            free: 450 * MIB,
            efi_dirs: vec!["BOOT".into(), "fedora".into()],
            ..Default::default()
        }),
    );
    let r = Request::new(Mode::AppleFree { region_start: None }, ids());
    no_kernels_on_esp(&plan(&r, &a).unwrap());
    a.inspection.esps.insert(
        "/dev/nvme0n1p4".into(),
        Ok(EspInfo {
            free: 450 * MIB,
            rot: true,
            efi_dirs: vec!["rot".into()],
            ..Default::default()
        }),
    );
    assert!(matches!(plan(&r, &a), Err(Refusal::Esp { .. })));
    a.inspection.esps.clear();
    assert!(matches!(plan(&r, &a), Err(Refusal::NotInspected { .. })));
}

// ---------------------------------------------------------------- finding 4: hibernation

#[test]
fn hibernated_windows_blocks_any_write_to_its_disk() {
    let free = free_target(&windows_inspected());
    for (state, hib) in [
        (FsState::Hibernated, true),
        (FsState::Dirty("not clean".into()), false),
    ] {
        let mut s = windows_inspected();
        s.inspection.fs.insert("/dev/nvme0n1p3".into(), state);
        // Free space only: the NTFS partition is not the shrink target.
        let r = plan(&alongside(&s, free.clone()), &s).unwrap_err();
        if hib {
            assert!(matches!(r, Refusal::WindowsHibernated { .. }), "{r:?}");
        } else {
            assert!(matches!(r, Refusal::DirtyFilesystem { .. }), "{r:?}");
        }
        // Erasing the whole disk destroys the file system anyway.
        assert!(plan(&erase(&s, "/dev/nvme0n1"), &s).is_ok());
    }
}

// ---------------------------------------------------------------- finding 5: temp dir

#[test]
fn private_temp_dir() {
    use rot_storage::inspect::PrivateDir;
    use std::os::unix::fs::MetadataExt;
    let parent = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let a = PrivateDir::new_in(&parent, "rot-esp-inspect-").unwrap();
    let b = PrivateDir::new_in(&parent, "rot-esp-inspect-").unwrap();
    assert_ne!(a.path(), b.path());
    let meta = std::fs::symlink_metadata(a.path()).unwrap();
    assert!(meta.is_dir());
    assert_eq!(meta.mode() & 0o777, 0o700);
    let path = a.path().to_path_buf();
    drop(a);
    assert!(!path.exists());
    assert!(PrivateDir::new_in(&parent.join("does-not-exist"), "x").is_err());
}

// ---------------------------------------------------------------- finding 3: receipt

/// The machine after an Erase installation of `p` on the empty NVMe disk.
fn after_install(p: &Plan) -> Snapshot {
    let mut s = snap("nvme_empty");
    let mut all = s.storage.all.clone();
    for d in all.iter_mut().filter(|d| d.kname == "nvme0n1") {
        d.ptuuid = Some(p.request.ids.disk_guid.clone());
    }
    for (i, v) in p.volumes.iter().enumerate() {
        all.push(BlockDev {
            name: format!("nvme0n1p{}", i + 1),
            kname: format!("nvme0n1p{}", i + 1),
            path: format!("/dev/nvme0n1p{}", i + 1),
            kind: "part".into(),
            size: v.bytes,
            start512: Some(v.start / 512),
            partn: Some(i as u32 + 1),
            partuuid: Some(v.partuuid.clone()),
            ptuuid: Some(p.request.ids.disk_guid.clone()),
            fstype: v.fstype.clone(),
            uuid: v.fs_id.clone(),
            pkname: Some("nvme0n1".into()),
            log_sec: 512,
            phy_sec: 512,
            ..Default::default()
        });
    }
    s.storage = rot_storage::lsblk::assemble(all);
    s
}

fn owned_roles(owned: &[OwnedResource]) -> Vec<Role> {
    owned
        .iter()
        .filter_map(|o| match o {
            OwnedResource::Partition { role, .. } => Some(*role),
            _ => None,
        })
        .collect()
}

fn edit_all(s: &mut Snapshot, f: impl Fn(&mut BlockDev)) {
    let mut all = s.storage.all.clone();
    all.iter_mut().for_each(f);
    s.storage = rot_storage::lsblk::assemble(all);
}

#[test]
fn receipt_round_trip_and_ownership() {
    let s = snap("nvme_empty");
    let mut r = erase(&s, "/dev/nvme0n1");
    r.encrypt = true;
    let p = plan(&r, &s).unwrap();
    let mut rc = Receipt::from_plan(&p, "0.1.0", "2026-12-08T12:00:00Z");
    rc.esp.as_mut().unwrap().paths_written = vec![
        "EFI/rot/systemd-bootx64.efi".into(),
        "loader/entries/rot.conf".into(),
    ];
    rc.boot_entries = vec!["rot.conf".into()];
    rc.packages = vec!["base".into(), "linux".into()];
    let root = rc.partitions.iter().find(|p| p.role == Role::Root).unwrap();
    assert_eq!(root.fs_id.as_deref(), Some(ids().luks_uuid.as_str()));
    assert_eq!(root.ptuuid.as_deref(), Some(ids().disk_guid.as_str()));
    let esp = rc.partitions.iter().find(|p| p.role == Role::Esp).unwrap();
    assert_eq!((esp.start, esp.size), (MIB, GIB));
    assert_eq!(esp.fs_id.as_deref(), Some("1A2B-3C4D"));
    let text = rc.to_toml().unwrap();
    assert!(text.contains("schema = 2"));
    assert_eq!(Receipt::from_toml(&text).unwrap(), rc);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("receipt-test");
    let path = dir.join("receipt.toml");
    rc.save(&path).unwrap();
    assert_eq!(Receipt::load(&path).unwrap(), rc);
    assert!(Receipt::from_toml(&text.replace("schema = 2", "schema = 1")).is_err());

    // Recorded ESP paths are validated on load.
    for bad in [
        "/EFI/rot/x.efi",
        "EFI/rot/../../EFI/Microsoft/Boot/bootmgfw.efi",
        "EFI/rot",
        "EFI/Microsoft/Boot/bootmgfw.efi",
        "loader/entries/arch.conf",
        "./EFI/rot/x.efi",
        "EFI//rot/x.efi",
        "",
    ] {
        assert!(!rot_storage::receipt::esp_path_ok(bad), "{bad}");
        let t = text.replace("EFI/rot/systemd-bootx64.efi", bad);
        assert!(Receipt::from_toml(&t).is_err(), "accepted {bad:?}");
    }

    // The installed system confirms every partition and the ESP paths.
    let after = after_install(&p);
    let owned = ownership_check(&rc, &after);
    assert_eq!(owned_roles(&owned), [Role::Esp, Role::Root]);
    assert!(
        owned
            .iter()
            .any(|o| matches!(o, OwnedResource::EspPaths { paths, .. } if paths.len() == 2))
    );

    // Any single difference and the root partition is not Rot's.
    let mutations: Vec<(&str, Mutation<BlockDev>)> = vec![
        ("start", Box::new(|d| *d.start512.as_mut().unwrap() += 2048)),
        ("size", Box::new(|d| d.size -= MIB)),
        ("fstype", Box::new(|d| d.fstype = Some("ext4".into()))),
        (
            "fs id",
            Box::new(|d| d.uuid = Some("99999999-9999-4999-8999-999999999999".into())),
        ),
    ];
    for (what, m) in mutations {
        let mut a = after_install(&p);
        edit_all(&mut a, |d| {
            if d.kname == "nvme0n1p2" {
                m(d)
            }
        });
        assert_eq!(
            owned_roles(&ownership_check(&rc, &a)),
            [Role::Esp],
            "ownership ignores {what}"
        );
    }
    // Same PARTUUIDs on a different disk, or another partition table.
    let mut other = after_install(&p);
    edit_all(&mut other, |d| {
        if d.kname == "nvme0n1" {
            d.serial = Some("CLONE".into());
            d.wwn = None;
        }
    });
    assert!(ownership_check(&rc, &other).is_empty());
    let mut other = after_install(&p);
    edit_all(&mut other, |d| {
        if d.kname == "nvme0n1" {
            d.ptuuid = Some("00000000-0000-4000-8000-000000000000".into());
        }
    });
    assert!(ownership_check(&rc, &other).is_empty());
    // A clone of the ESP anywhere: the ESP and its paths are not confirmed.
    let mut dup = after_install(&p);
    let mut all = dup.storage.all.clone();
    let mut clone = all.iter().find(|d| d.kname == "nvme0n1p1").unwrap().clone();
    clone.name = "sda3".into();
    clone.kname = "sda3".into();
    clone.path = "/dev/sda3".into();
    clone.pkname = Some("sda".into());
    all.push(clone);
    dup.storage = rot_storage::lsblk::assemble(all);
    let owned = ownership_check(&rc, &dup);
    assert_eq!(owned_roles(&owned), [Role::Root]);
    assert!(
        !owned
            .iter()
            .any(|o| matches!(o, OwnedResource::EspPaths { .. }))
    );

    // With nothing confirmed, nothing is owned.
    assert!(ownership_check(&rc, &snap("nvme_empty")).is_empty());
}

// ── removal by receipt ──────────────────────────────────────────────────────

/// A receipt naming partitions of `s` as Rot's: `(partition path, role, created by Rot)`.
fn receipt_for(s: &Snapshot, parts: &[(&str, Role, bool)], esp_paths: &[&str]) -> Receipt {
    let mut partitions = Vec::new();
    let mut esp = None;
    for (path, role, created) in parts {
        let (disk, p) = s.storage.partition(path).unwrap();
        let partuuid = p.partuuid.clone().unwrap();
        if *role == Role::Esp {
            esp = Some(rot_storage::receipt::ReceiptEsp {
                partuuid: partuuid.clone(),
                paths_written: esp_paths.iter().map(|p| p.to_string()).collect(),
            });
        }
        partitions.push(rot_storage::receipt::ReceiptPartition {
            partuuid,
            role: *role,
            fstype: p.fstype.clone(),
            fs_id: p.uuid.clone(),
            disk_id: disk.stable_id(),
            ptuuid: disk.dev.ptuuid.clone(),
            start: p.start512.unwrap() * 512,
            size: p.size,
            created_by_rot: *created,
        });
    }
    Receipt {
        schema: rot_storage::receipt::RECEIPT_SCHEMA,
        rot_version: "0.1.0".into(),
        created: "2026-12-09T00:00:00Z".into(),
        platform: "pc".into(),
        firmware: Firmware::Uefi,
        partitions,
        luks: None,
        subvolumes: Vec::new(),
        esp,
        boot_entries: Vec::new(),
        packages: Vec::new(),
    }
}

#[test]
fn removal_touches_only_confirmed_receipt_resources() {
    use rot_storage::remove::{EfiEntry, plan_removal, revalidate_removal};
    let s = snap("windows");
    let esp = s.storage.partition("/dev/nvme0n1p1").unwrap().1.clone();
    let esp_uuid = esp.partuuid.clone().unwrap();
    let mut r = receipt_for(
        &s,
        &[
            ("/dev/nvme0n1p1", Role::Esp, false),
            ("/dev/nvme0n1p4", Role::Root, true),
        ],
        &["EFI/rot/grubx64.efi"],
    );
    let entry = |n: &str, label: &str, path: &str| EfiEntry {
        number: n.into(),
        label: label.into(),
        partuuid: Some(esp_uuid.to_ascii_lowercase()),
        path: Some(path.into()),
    };
    let efi = [
        entry(
            "0000",
            "Windows Boot Manager",
            "\\EFI\\Microsoft\\Boot\\bootmgfw.efi",
        ),
        entry("0003", "Rot", "\\EFI\\rot\\grubx64.efi"),
    ];
    let removal = plan_removal(&r, &s, &efi).unwrap();
    // The shared ESP is never wiped or deleted: only Rot's file goes.
    assert_eq!(removal.partitions.len(), 1);
    assert_eq!(removal.partitions[0].path, "/dev/nvme0n1p4");
    assert!(removal.partitions[0].delete);
    let files = removal.esp_files.as_ref().unwrap();
    assert_eq!(files.paths, ["EFI/rot/grubx64.efi"]);
    assert_eq!(removal.efi_entries.len(), 1);
    assert_eq!(removal.efi_entries[0].number, "0003");
    let argv: Vec<String> = removal
        .steps()
        .iter()
        .map(|s| format!("{} {}", s.program, s.args.join(" ")))
        .collect();
    assert!(argv.contains(&"sfdisk --lock --delete /dev/nvme0n1 4".to_string()));
    assert!(argv.contains(&"rm -f -- /run/rot-remove/esp/EFI/rot/grubx64.efi".to_string()));
    assert!(
        !argv
            .iter()
            .any(|a| a.starts_with("wipefs") && a.contains("nvme0n1p1"))
    );
    let digest = removal.digest();
    revalidate_removal(&removal, &digest, &s, &efi).unwrap();
    assert!(revalidate_removal(&removal, "x", &s, &efi).is_err());
    // A new firmware entry changes the plan: refused until reviewed again.
    let mut more = efi.to_vec();
    more.push(entry("0004", "Rot", "\\EFI\\rot\\shim.efi"));
    assert!(revalidate_removal(&removal, &digest, &s, &more).is_err());

    // A partition whose recorded size differs is not Rot's: left alone.
    r.partitions[1].size += 512;
    let removal = plan_removal(&r, &s, &efi).unwrap();
    assert!(removal.partitions.is_empty());
    assert_eq!(removal.unconfirmed.len(), 1);
    // Nothing confirmed at all: refused.
    r.esp = None;
    r.partitions.remove(0);
    assert!(plan_removal(&r, &s, &efi).is_err());
}

#[test]
fn removal_refuses_mounted_partitions() {
    let s = snap("mounted");
    let path = s
        .storage
        .disks
        .iter()
        .flat_map(|d| &d.parts)
        .find(|p| p.mounted() && p.partuuid.is_some())
        .map(|p| p.path.clone())
        .unwrap();
    let r = receipt_for(&s, &[(&path, Role::Root, true)], &[]);
    let err = rot_storage::remove::plan_removal(&r, &s, &[]).unwrap_err();
    assert!(matches!(err, Refusal::InUse { .. }), "{err}");
}
