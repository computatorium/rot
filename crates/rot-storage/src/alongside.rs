//! Where Rot can go next to the systems already on a disk: free space, or
//! space taken from the end of an unmounted, healthy NTFS or ext4 partition.
//! Pure: reads only the snapshot.
//!
//! Rot's own boot partition (XBOOTLDR, 1 GiB) and root partition are created;
//! the existing EFI system partition is shared and never formatted.

use crate::discover::{Firmware, Snapshot};
use crate::inspect::{EspInfo, FsState, ShrinkFs, system_partition};
use crate::lsblk::{self, BlockDev, Disk, FreeRegion, gpt};
use crate::refusal::Refusal;
use crate::request::{AlongsideTarget, EspChoice};
use crate::safety;
use crate::units::{GIB, MIB, align_down, align_up, human_bytes};

pub const MIN_ROOT: u64 = 16 * GIB;
pub const RECOMMENDED_ROOT: u64 = 40 * GIB;
/// Rot's XBOOTLDR partition when it shares another system's ESP.
pub const BOOT_SIZE: u64 = GIB;
pub const MIN_TOTAL: u64 = BOOT_SIZE + MIN_ROOT;
pub const RECOMMENDED_TOTAL: u64 = BOOT_SIZE + RECOMMENDED_ROOT;
/// systemd-boot, loader.conf and a few small entries go on a shared ESP.
pub const ESP_FREE_NEEDED: u64 = 4 * MIB;
/// Room a shrunk system keeps beyond its file system's minimum: the larger of these.
pub const KEEP_MARGIN: u64 = 10 * GIB;
pub const KEEP_MARGIN_PERCENT: u64 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shrink {
    pub path: String,
    pub partuuid: String,
    pub partn: u32,
    pub fs: ShrinkFs,
    /// Logical sectors, inclusive.
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub fs_min: u64,
    /// The smallest size the partition may be given.
    pub min_keep: u64,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    /// How a request selects this space.
    pub target: AlongsideTarget,
    pub disk_id: String,
    pub disk: String,
    pub esp: String,
    pub esp_partuuid: String,
    /// The first sector Rot may use when it takes all it can.
    pub start: u64,
    /// The last sector Rot may use.
    pub end: u64,
    pub log_sec: u64,
    pub shrink: Option<Shrink>,
    pub max: u64,
    pub default: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unusable {
    pub what: String,
    pub why: Refusal,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spaces {
    pub spaces: Vec<Space>,
    pub unusable: Vec<Unusable>,
}

/// Rot's two partitions for a chosen size, and the shrunk partition's new last sector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub boot: (u64, u64),
    pub root: (u64, u64),
    pub shrink_end: Option<u64>,
}

pub fn keep_margin(fs_min: u64) -> u64 {
    KEEP_MARGIN.max(fs_min / 100 * KEEP_MARGIN_PERCENT)
}

impl Space {
    fn align(&self) -> u64 {
        (MIB / self.log_sec).max(1)
    }

    pub fn shrinks(&self) -> bool {
        self.shrink.is_some()
    }

    /// Partitions for `size` bytes (a multiple of 1 MiB between MIN_TOTAL and max).
    pub fn layout(&self, size: u64) -> Option<Layout> {
        if size < MIN_TOTAL || size > self.max || !size.is_multiple_of(MIB) {
            return None;
        }
        let ls = self.log_sec;
        let sectors = size / ls;
        let start = match &self.shrink {
            None => self.start,
            Some(_) => align_down(self.end + 1 - sectors, self.align()),
        };
        let end = start + sectors - 1;
        if start < self.start || end > self.end {
            return None;
        }
        let boot_end = start + BOOT_SIZE / ls - 1;
        let shrink_end = match &self.shrink {
            Some(s) if start <= s.end => Some(start - 1),
            _ => None,
        };
        Some(Layout {
            boot: (start, boot_end),
            root: (boot_end + 1, end),
            shrink_end,
        })
    }

    /// Size the shrunk partition keeps for a chosen Rot size.
    pub fn kept(&self, size: u64) -> Option<u64> {
        let s = self.shrink.as_ref()?;
        let l = self.layout(size)?;
        Some(match l.shrink_end {
            Some(e) => (e + 1 - s.start) * self.log_sec,
            None => s.size,
        })
    }
}

/// Whether a disk can take Rot next to what is on it at all.
pub fn check_disk(snap: &Snapshot, disk: &Disk) -> Result<(), Refusal> {
    if snap.firmware != Firmware::Uefi {
        return Err(Refusal::Firmware(
            "This computer was started in legacy BIOS mode. Installing next to other systems needs UEFI; on BIOS only erasing a whole disk is supported.".into(),
        ));
    }
    safety::check_table_disk(snap, disk)?;
    let path = disk.dev.path.clone();
    if disk.dev.pttype.as_deref() != Some("gpt") {
        return Err(Refusal::UnsupportedLayout {
            disk: path,
            detail: match disk.dev.pttype.as_deref() {
                Some(t) => format!(
                    "it has a {} partition table; installing next to other systems needs GPT",
                    t.to_uppercase()
                ),
                None => "it has no partition table; erase it instead".into(),
            },
        });
    }
    if disk.ranges().is_none() {
        return Err(Refusal::UnsupportedLayout {
            disk: path,
            detail: "the positions of its partitions could not be read completely".into(),
        });
    }
    if disk.parts.iter().any(|p| p.parttype_is(gpt::XBOOTLDR)) {
        return Err(Refusal::UnsupportedLayout {
            disk: path,
            detail: "another system already uses its extended boot partition (XBOOTLDR)".into(),
        });
    }
    if disk.parts.len() + 2 > 128 {
        return Err(Refusal::UnsupportedLayout {
            disk: path,
            detail: "its partition table has no free entries".into(),
        });
    }
    Ok(())
}

/// The ESP Rot shares on this disk, checked for use.
pub fn disk_esp<'a>(
    snap: &Snapshot,
    disk: &'a Disk,
    choice: &EspChoice,
) -> Result<&'a BlockDev, Refusal> {
    let esp = match choice {
        EspChoice::Format { .. } => {
            return Err(Refusal::InvalidRequest(
                "A shared EFI system partition is never formatted when installing next to other systems.".into(),
            ));
        }
        EspChoice::Reuse { partuuid } => {
            let p = disk
                .part_by_partuuid(partuuid)
                .ok_or_else(|| Refusal::PartitionNotFound {
                    partuuid: partuuid.clone(),
                })?;
            if !p.is_esp_type() {
                return Err(Refusal::Esp {
                    device: p.path.clone(),
                    detail: "it is not marked as an EFI system partition".into(),
                });
            }
            p
        }
        EspChoice::Auto => {
            let esps: Vec<&BlockDev> = disk.parts.iter().filter(|p| p.is_esp_type()).collect();
            match esps.as_slice() {
                [one] => *one,
                [] => {
                    return Err(Refusal::UnsupportedLayout {
                        disk: disk.dev.path.clone(),
                        detail: "it has no EFI system partition".into(),
                    });
                }
                _ => {
                    return Err(Refusal::UnsupportedLayout {
                        disk: disk.dev.path.clone(),
                        detail: "it has several EFI system partitions; choose one".into(),
                    });
                }
            }
        }
    };
    safety::check_partition(snap, disk, esp)?;
    if esp.fstype.as_deref() != Some("vfat") {
        return Err(Refusal::Esp {
            device: esp.path.clone(),
            detail: "it has no FAT file system".into(),
        });
    }
    if esp.partuuid.is_none() {
        return Err(Refusal::Esp {
            device: esp.path.clone(),
            detail: "it has no PARTUUID".into(),
        });
    }
    esp_problem(&esp.path, snap.inspection.esps.get(&esp.path))?;
    Ok(esp)
}

/// Why an inspected ESP cannot be shared.
pub fn esp_problem(device: &str, info: Option<&Result<EspInfo, String>>) -> Result<(), Refusal> {
    let err = |detail: String| {
        Err(Refusal::Esp {
            device: device.to_string(),
            detail,
        })
    };
    match info {
        None => Err(Refusal::NotInspected {
            device: device.to_string(),
            detail: "its contents are unknown; the installer needs root privileges to read it"
                .into(),
        }),
        Some(Err(e)) => err(format!("it could not be read: {e}")),
        Some(Ok(i)) if i.rot => {
            err("another Rot installation boots from it; its boot files would be replaced".into())
        }
        Some(Ok(i)) if i.free < ESP_FREE_NEEDED => err(format!(
            "it has only {} free; {} are needed",
            human_bytes(i.free),
            human_bytes(ESP_FREE_NEEDED)
        )),
        Some(Ok(_)) => Ok(()),
    }
}

fn gap_space(snap_disk: &Disk, esp: &BlockDev, r: FreeRegion) -> Option<Space> {
    let disk = snap_disk;
    let ls = disk.log_sec();
    let start = align_up(r.start, disk.align());
    if start > r.end {
        return None;
    }
    let max = align_down((r.end + 1 - start) * ls, MIB);
    (max >= MIN_TOTAL).then(|| Space {
        target: AlongsideTarget::Free { start },
        disk_id: disk.stable_id(),
        disk: disk.dev.path.clone(),
        esp: esp.path.clone(),
        esp_partuuid: esp.partuuid.clone().unwrap_or_default(),
        start,
        end: r.end,
        log_sec: ls,
        shrink: None,
        max,
        default: max,
        reason: format!("{} of free space on {}", human_bytes(max), disk.dev.path),
    })
}

/// The space after `p` that Rot can take: its own end plus any free region right after it.
pub fn shrink_space(
    disk: &Disk,
    esp: &BlockDev,
    p: &BlockDev,
    fs: ShrinkFs,
    fs_min: u64,
) -> Result<Space, Refusal> {
    let unshrinkable = |reason: String| Refusal::Unshrinkable {
        device: p.path.clone(),
        reason,
    };
    let ls = disk.log_sec();
    let align = disk.align();
    let (start, end) = p
        .sector_range(ls)
        .ok_or_else(|| unshrinkable("its position on the disk is not known".into()))?;
    let region_end = lsblk::free_regions(disk)
        .into_iter()
        .find(|r| r.start == end + 1)
        .map(|r| r.end)
        .unwrap_or(end);
    let min_keep = align_up(fs_min + keep_margin(fs_min), MIB);
    let first = align_up(start + min_keep.div_ceil(ls), align);
    if first > end {
        return Err(unshrinkable(format!(
            "it is too full: it needs to keep {} and is {}",
            human_bytes(min_keep),
            human_bytes(p.size)
        )));
    }
    let max = align_down((region_end + 1 - first) * ls, MIB);
    if max < MIN_TOTAL {
        return Err(unshrinkable(format!(
            "only {} could be freed; Rot needs {}",
            human_bytes(max),
            human_bytes(MIN_TOTAL)
        )));
    }
    let partn = p
        .partn
        .ok_or_else(|| unshrinkable("its partition number is not known".into()))?;
    let partuuid = p
        .partuuid
        .clone()
        .ok_or_else(|| unshrinkable("it has no PARTUUID".into()))?;
    let adjacent = (region_end - end) * ls;
    let free = p.size.saturating_sub(fs_min);
    let mut default = align_down(free / 2 + adjacent, MIB).clamp(MIN_TOTAL, max);
    if default < RECOMMENDED_TOTAL {
        default = RECOMMENDED_TOTAL.min(max);
    }
    let mut space = Space {
        target: AlongsideTarget::Shrink {
            partuuid: partuuid.clone(),
        },
        disk_id: disk.stable_id(),
        disk: disk.dev.path.clone(),
        esp: esp.path.clone(),
        esp_partuuid: esp.partuuid.clone().unwrap_or_default(),
        start: first,
        end: region_end,
        log_sec: ls,
        shrink: Some(Shrink {
            path: p.path.clone(),
            partuuid,
            partn,
            fs,
            start,
            end,
            size: p.size,
            fs_min,
            min_keep,
            label: p.display_label(),
        }),
        max,
        default,
        reason: String::new(),
    };
    let kept = space.kept(default).unwrap_or(p.size);
    space.reason = format!(
        "about half of the free space on \"{}\"; it keeps {} with {} free",
        p.display_label(),
        human_bytes(kept),
        human_bytes(kept.saturating_sub(fs_min))
    );
    Ok(space)
}

/// A partition offered for shrinking, with every hazard checked.
pub fn shrink_candidate(
    snap: &Snapshot,
    disk: &Disk,
    esp: &BlockDev,
    p: &BlockDev,
) -> Result<Space, Refusal> {
    safety::check_partition(snap, disk, p)?;
    if system_partition(p) {
        return Err(Refusal::Unshrinkable {
            device: p.path.clone(),
            reason: "it is a system partition".into(),
        });
    }
    let Some(fs) = ShrinkFs::of(p.fstype.as_deref()) else {
        return Err(Refusal::Unshrinkable {
            device: p.path.clone(),
            reason: format!(
                "{} cannot be shrunk safely by the installer",
                p.fstype.as_deref().unwrap_or("an unknown file system")
            ),
        });
    };
    match snap.inspection.fs.get(&p.path) {
        None => Err(Refusal::NotInspected {
            device: p.path.clone(),
            detail: "its file system was not checked; the installer needs root privileges for that"
                .into(),
        }),
        Some(FsState::Hibernated) => Err(Refusal::WindowsHibernated {
            device: p.path.clone(),
        }),
        Some(FsState::Dirty(d)) => Err(Refusal::DirtyFilesystem {
            device: p.path.clone(),
            detail: d.clone(),
        }),
        Some(FsState::Refused(d)) => Err(Refusal::Unshrinkable {
            device: p.path.clone(),
            reason: d.clone(),
        }),
        Some(FsState::Shrinkable { min }) => shrink_space(disk, esp, p, fs, *min),
    }
}

/// The space a request names on a disk.
pub fn space_for(
    snap: &Snapshot,
    disk: &Disk,
    esp_choice: &EspChoice,
    target: &AlongsideTarget,
) -> Result<Space, Refusal> {
    check_disk(snap, disk)?;
    let esp = disk_esp(snap, disk, esp_choice)?;
    match target {
        AlongsideTarget::Free { start } => lsblk::free_regions(disk)
            .into_iter()
            .filter_map(|r| gap_space(disk, esp, r))
            .find(|s| s.start == *start)
            .ok_or_else(|| {
                Refusal::NoSpace(format!(
                    "There is no usable free space starting at sector {start} on {}.",
                    disk.dev.path
                ))
            }),
        AlongsideTarget::Shrink { partuuid } => {
            let p = disk
                .part_by_partuuid(partuuid)
                .ok_or_else(|| Refusal::PartitionNotFound {
                    partuuid: partuuid.clone(),
                })?;
            shrink_candidate(snap, disk, esp, p)
        }
    }
}

/// Every place Rot could go next to existing systems, and why others cannot be used.
pub fn spaces(snap: &Snapshot) -> Spaces {
    let mut out = Spaces::default();
    for disk in &snap.storage.disks {
        let removable =
            disk.dev.removable || disk.dev.hotplug || disk.dev.tran.as_deref() == Some("usb");
        let esp = check_disk(snap, disk).and_then(|_| disk_esp(snap, disk, &EspChoice::Auto));
        let esp = match esp {
            Ok(e) => e,
            Err(why) => {
                if !removable {
                    out.unusable.push(Unusable {
                        what: disk.identity_line(),
                        why,
                    });
                }
                continue;
            }
        };
        for r in lsblk::free_regions(disk) {
            if let Some(s) = gap_space(disk, esp, r) {
                out.spaces.push(s);
            }
        }
        for p in disk.parts.iter().filter(|p| !system_partition(p)) {
            if p.size < MIN_TOTAL || ShrinkFs::of(p.fstype.as_deref()).is_none() && !is_hazard(p) {
                continue;
            }
            match shrink_candidate(snap, disk, esp, p) {
                Ok(s) => out.spaces.push(s),
                Err(why) => out.unusable.push(Unusable {
                    what: p.describe(),
                    why,
                }),
            }
        }
    }
    out
}

/// Partitions worth explaining when they cannot be used (BitLocker, LUKS, ...).
fn is_hazard(p: &BlockDev) -> bool {
    p.fstype.as_deref() == Some("BitLocker") || safety::member_kind(p.fstype.as_deref()).is_some()
}

/// The space Rot suggests: plenty of free space first, then the partition that
/// can give the most, then any free space that is large enough.
pub fn suggest(spaces: &[Space]) -> Option<(&Space, &'static str)> {
    let gaps = || spaces.iter().filter(|s| !s.shrinks());
    if let Some(g) = gaps()
        .filter(|s| s.max >= RECOMMENDED_TOTAL)
        .max_by_key(|s| s.max)
    {
        return Some((g, "the largest free space; nothing else changes"));
    }
    if let Some(s) = spaces.iter().filter(|s| s.shrinks()).max_by_key(|s| s.max) {
        return Some((s, "the partition that can give the most space"));
    }
    gaps()
        .max_by_key(|s| s.max)
        .map(|g| (g, "the largest free space; nothing else changes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsblk::{assemble, parse_lsblk};

    /// A 100 GiB disk: ESP 1 MiB-101 MiB, NTFS from 101 MiB to 80 GiB, then free space.
    fn disk() -> Disk {
        let json = format!(
            r#"{{"blockdevices":[
            {{"name":"sda","type":"disk","size":{},"pttype":"gpt","log-sec":512}},
            {{"name":"sda1","type":"part","size":{},"start":2048,"partn":1,"pkname":"sda","parttype":"{}","partuuid":"e","fstype":"vfat","log-sec":512}},
            {{"name":"sda2","type":"part","size":{},"start":{},"partn":2,"pkname":"sda","parttype":"{}","partuuid":"w","fstype":"ntfs","log-sec":512}}]}}"#,
            100 * GIB,
            100 * MIB,
            gpt::ESP,
            80 * GIB - 101 * MIB,
            101 * MIB / 512,
            gpt::MS_BASIC_DATA,
        );
        assemble(parse_lsblk(&json).unwrap()).disks.remove(0)
    }

    #[test]
    fn margin() {
        assert_eq!(keep_margin(30 * GIB), KEEP_MARGIN);
        assert_eq!(keep_margin(300 * GIB), 30 * GIB);
    }

    #[test]
    fn gap_and_shrink_arithmetic() {
        let d = disk();
        let esp = d.parts[0].clone();
        let gaps = lsblk::free_regions(&d);
        assert_eq!(gaps.len(), 2);
        assert!(gap_space(&d, &esp, gaps[0]).is_none());
        let gap = gap_space(&d, &esp, gaps[1]).unwrap();
        assert_eq!(gap.start, 80 * GIB / 512);
        assert_eq!(gap.max, 20 * GIB - MIB);
        let l = gap.layout(gap.max).unwrap();
        assert_eq!(l.boot, (gap.start, gap.start + GIB / 512 - 1));
        assert!(l.root.1 <= gap.end && l.shrink_end.is_none());
        assert!(gap.layout(gap.max + MIB).is_none());
        assert!(gap.layout(MIN_TOTAL - MIB).is_none());
        assert!(gap.layout(MIN_TOTAL + 1).is_none());

        let ntfs = &d.parts[1];
        let sp = shrink_space(&d, &esp, ntfs, ShrinkFs::Ntfs, 20 * GIB).unwrap();
        let sh = sp.shrink.as_ref().unwrap();
        assert_eq!(sh.min_keep, 30 * GIB);
        assert_eq!(sp.start, (101 * MIB + 30 * GIB) / 512);
        assert_eq!(sp.end, gap.end);
        assert_eq!(sp.max, (100 * GIB - MIB) - (101 * MIB + 30 * GIB));
        let all = sp.layout(sp.max).unwrap();
        assert_eq!(all.shrink_end, Some(sp.start - 1));
        assert_eq!(sp.kept(sp.max), Some(30 * GIB));
        // Smaller than the free space after the partition: the partition is not shrunk.
        let small = sp.layout(MIN_TOTAL).unwrap();
        assert_eq!(small.shrink_end, None);
        assert_eq!(sp.kept(MIN_TOTAL), Some(ntfs.size));
        // Default: half the free space in the partition plus the space after it.
        let after = (sp.end - sh.end) * 512;
        assert_eq!(
            sp.default,
            align_down((80 * GIB - 101 * MIB - 20 * GIB) / 2 + after, MIB)
        );
        let l = sp.layout(sp.default).unwrap();
        let new_end = l.shrink_end.unwrap();
        assert_eq!(new_end + 1, l.boot.0);
        assert!((new_end + 1 - sh.start) * 512 >= sh.min_keep);
        assert_eq!(l.boot.0 % (MIB / 512), 0);

        let full = shrink_space(&d, &esp, ntfs, ShrinkFs::Ntfs, 75 * GIB);
        assert!(
            matches!(full, Err(Refusal::Unshrinkable { reason, .. }) if reason.contains("too full"))
        );
    }
}
