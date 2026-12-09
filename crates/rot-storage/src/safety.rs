//! Hazard checks shared by every planning mode. Pure.

use crate::discover::Snapshot;
use crate::inspect::FsState;
use crate::lsblk::{BlockDev, Disk};
use crate::refusal::Refusal;

/// Multi-device or encrypted-container signatures Rot never writes into.
pub fn member_kind(fstype: Option<&str>) -> Option<&'static str> {
    Some(match fstype? {
        "crypto_LUKS" => "LUKS",
        "LVM2_member" => "LVM",
        "linux_raid_member"
        | "isw_raid_member"
        | "ddf_raid_member"
        | "adaptec_raid_member"
        | "hpt45x_raid_member"
        | "nvidia_raid_member"
        | "promise_fasttrack_raid_member"
        | "silicon_medley_raid_member"
        | "via_raid_member"
        | "jmicron_raid_member" => "RAID",
        "zfs_member" => "ZFS",
        "bcache" => "bcache",
        "ceph" => "Ceph",
        _ => return None,
    })
}

/// Members that may span several disks: erasing one disk breaks the others.
pub fn spans_disks(fstype: Option<&str>) -> bool {
    matches!(
        member_kind(fstype),
        Some("LVM" | "RAID" | "ZFS" | "bcache" | "Ceph")
    )
}

fn is_boot_disk(snap: &Snapshot, disk: &Disk) -> bool {
    snap.boot_disk.as_deref() == Some(disk.dev.kname.as_str())
}

/// A disk whose partition table Rot will change.
pub fn check_table_disk(snap: &Snapshot, disk: &Disk) -> Result<(), Refusal> {
    let path = &disk.dev.path;
    if is_boot_disk(snap, disk) {
        return Err(Refusal::BootDevice {
            device: path.clone(),
        });
    }
    if disk.dev.read_only {
        return Err(Refusal::ReadOnly {
            device: path.clone(),
        });
    }
    if let Some(what) = member_kind(disk.dev.fstype.as_deref()) {
        return Err(Refusal::ForeignMember {
            device: path.clone(),
            what: what.into(),
        });
    }
    if disk.dev.fstype.as_deref() == Some("BitLocker") {
        return Err(Refusal::BitLocker {
            device: path.clone(),
        });
    }
    Ok(())
}

/// A whole disk that will be erased: nothing on it may be in use, held, part of
/// a multi-disk set, or Apple's.
pub fn check_erase_disk(snap: &Snapshot, disk: &Disk) -> Result<(), Refusal> {
    check_table_disk(snap, disk)?;
    if let Some(reason) = disk.busy.first() {
        return Err(Refusal::InUse {
            device: disk.dev.path.clone(),
            reason: reason.clone(),
        });
    }
    for p in &disk.parts {
        if let Some(why) = snap.inspection.held.get(&p.path) {
            return Err(Refusal::InUse {
                device: p.path.clone(),
                reason: why.clone(),
            });
        }
        if spans_disks(p.fstype.as_deref()) {
            return Err(Refusal::ForeignMember {
                device: p.path.clone(),
                what: member_kind(p.fstype.as_deref()).unwrap_or("member").into(),
            });
        }
        if p.is_apple_type() || p.fstype.as_deref() == Some("apfs") {
            return Err(Refusal::AppleProtected {
                device: p.path.clone(),
                what: p
                    .parttypename
                    .clone()
                    .unwrap_or_else(|| "Apple partition".into()),
            });
        }
    }
    Ok(())
}

/// A disk Rot writes to (partition table, shrink, ESP files) must not hold an
/// NTFS file system of a hibernated Windows or with Fast Startup, or a dirty
/// one, other than partitions the plan erases (`erased`, device paths).
/// Returns warnings for NTFS file systems that were not inspected.
pub fn check_ntfs_on_disk(
    snap: &Snapshot,
    disk: &Disk,
    erased: &[&str],
) -> Result<Vec<String>, Refusal> {
    let mut warnings = Vec::new();
    for p in &disk.parts {
        // Recovery and other system partitions are not inspected and never
        // hold a hibernated Windows.
        if p.fstype.as_deref() != Some("ntfs")
            || erased.contains(&p.path.as_str())
            || crate::inspect::system_partition(p)
        {
            continue;
        }
        match snap.inspection.fs.get(&p.path) {
            Some(FsState::Hibernated) => {
                return Err(Refusal::WindowsHibernated {
                    device: p.path.clone(),
                });
            }
            Some(FsState::Dirty(d)) => {
                return Err(Refusal::DirtyFilesystem {
                    device: p.path.clone(),
                    detail: d.clone(),
                });
            }
            Some(_) => {}
            None => warnings.push(format!(
                "The NTFS file system on {} was not checked for Windows hibernation or Fast Startup; shut Windows down fully before installing.",
                p.path
            )),
        }
    }
    Ok(warnings)
}

/// A partition that will be mounted (and possibly formatted or shrunk).
pub fn check_partition(snap: &Snapshot, disk: &Disk, p: &BlockDev) -> Result<(), Refusal> {
    if is_boot_disk(snap, disk) {
        return Err(Refusal::BootDevice {
            device: p.path.clone(),
        });
    }
    if p.read_only || disk.dev.read_only {
        return Err(Refusal::ReadOnly {
            device: p.path.clone(),
        });
    }
    if p.is_apple_type() || p.fstype.as_deref() == Some("apfs") {
        return Err(Refusal::AppleProtected {
            device: p.path.clone(),
            what: p.parttypename.clone().unwrap_or_else(|| "APFS".into()),
        });
    }
    if let Some(reason) = snap.storage.partition_busy(p).into_iter().next() {
        return Err(Refusal::InUse {
            device: p.path.clone(),
            reason,
        });
    }
    if let Some(why) = snap.inspection.held.get(&p.path) {
        return Err(Refusal::InUse {
            device: p.path.clone(),
            reason: why.clone(),
        });
    }
    if p.fstype.as_deref() == Some("BitLocker") {
        return Err(Refusal::BitLocker {
            device: p.path.clone(),
        });
    }
    if let Some(what) = member_kind(p.fstype.as_deref()) {
        return Err(Refusal::ForeignMember {
            device: p.path.clone(),
            what: what.into(),
        });
    }
    Ok(())
}
