//! Where Rot can go next to the systems already on a PC: free space, or space taken from
//! the end of an unmounted NTFS or ext4 partition. Pure: reads only the probe.

use crate::install::probe::Probe;
use crate::install::probe::inspect::{self, EspInfo, ShrinkFs};
use crate::install::probe::storage::{self as lsb, BlockDev, Disk};
use crate::install::storage::{MIN_ROOT, RECOMMENDED_ROOT};
use crate::install::units::{GIB, MIB, human_bytes};

pub const XBOOT_SIZE: u64 = GIB;
pub const MIN_TOTAL: u64 = XBOOT_SIZE + MIN_ROOT;
pub const RECOMMENDED_TOTAL: u64 = XBOOT_SIZE + RECOMMENDED_ROOT;
/// systemd-boot, loader.conf and a few small entries go on a shared EFI system partition.
pub const ESP_FREE_NEEDED: u64 = 4 * MIB;
/// Room a shrunk system keeps beyond its file system's minimum: the larger of these.
pub const KEEP_MARGIN: u64 = 10 * GIB;
pub const KEEP_MARGIN_PERCENT: u64 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shrink {
    pub part: String,
    pub partn: u32,
    pub fs: ShrinkFs,
    /// Sectors, inclusive.
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub fs_min: u64,
    /// The smallest size the partition may be given.
    pub min_keep: u64,
    pub parttype: String,
    pub partuuid: String,
    pub name: Option<String>,
    pub flags: Option<String>,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    pub id: String,
    pub disk: String,
    pub esp: String,
    /// The last sector Rot may use; Rot's partitions end here when space is taken from a partition.
    pub end: u64,
    /// The first sector Rot may use when it takes all it can.
    pub start: u64,
    pub log_sec: u64,
    pub shrink: Option<Shrink>,
    pub max: u64,
    pub default: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unusable {
    pub what: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spaces {
    pub spaces: Vec<Space>,
    pub unusable: Vec<Unusable>,
}

/// Rot's two partitions for a chosen size, and the shrunk partition's new last sector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub xboot: (u64, u64),
    pub root: (u64, u64),
    pub shrink_end: Option<u64>,
}

fn align_up(x: u64, a: u64) -> u64 {
    x.div_ceil(a) * a
}

fn align_down(x: u64, a: u64) -> u64 {
    x / a * a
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
        let xboot_end = start + XBOOT_SIZE / ls - 1;
        let shrink_end = match &self.shrink {
            Some(s) if start <= s.end => Some(start - 1),
            _ => None,
        };
        Some(Layout {
            xboot: (start, xboot_end),
            root: (xboot_end + 1, end),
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

fn label(p: &BlockDev) -> String {
    p.label
        .clone()
        .or_else(|| p.partlabel.clone())
        .unwrap_or_else(|| p.path.clone())
}

pub fn describe(p: &BlockDev) -> String {
    format!(
        "{} ({}, \"{}\", {})",
        p.path,
        p.fstype.as_deref().unwrap_or("unknown"),
        label(p),
        human_bytes(p.size)
    )
}

fn gap_space(disk: &Disk, esp: &BlockDev, r: lsb::FreeRegion) -> Option<Space> {
    let ls = disk.log_sec();
    let align = (MIB / ls).max(1);
    let start = align_up(r.start, align);
    if start > r.end {
        return None;
    }
    let max = align_down((r.end + 1 - start) * ls, MIB);
    (max >= MIN_TOTAL).then(|| Space {
        id: format!("free:{}:{start}", disk.dev.path),
        disk: disk.dev.path.clone(),
        esp: esp.path.clone(),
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
) -> Result<Space, String> {
    let ls = disk.log_sec();
    let align = (MIB / ls).max(1);
    let (start, end) = p
        .sector_range(ls)
        .ok_or("its position on the disk is not known")?;
    let region_end = lsb::free_regions(disk)
        .into_iter()
        .find(|r| r.start == end + 1)
        .map(|r| r.end)
        .unwrap_or(end);
    let min_keep = align_up(fs_min + keep_margin(fs_min), MIB);
    let first = align_up(start + min_keep.div_ceil(ls), align);
    if first > end {
        return Err(format!(
            "too full: it needs to keep {} and is {}",
            human_bytes(min_keep),
            human_bytes(p.size)
        ));
    }
    let max = align_down((region_end + 1 - first) * ls, MIB);
    if max < MIN_TOTAL {
        return Err(format!(
            "only {} could be freed; Rot needs {}",
            human_bytes(max),
            human_bytes(MIN_TOTAL)
        ));
    }
    let partn = p.partn.ok_or("its partition number is not known")?;
    let adjacent = (region_end - end) * ls;
    let free = p.size.saturating_sub(fs_min);
    let mut default = align_down(free / 2 + adjacent, MIB).clamp(MIN_TOTAL, max);
    if default < RECOMMENDED_TOTAL {
        default = RECOMMENDED_TOTAL.min(max);
    }
    let mut space = Space {
        id: format!("shrink:{}", p.path),
        disk: disk.dev.path.clone(),
        esp: esp.path.clone(),
        start: first,
        end: region_end,
        log_sec: ls,
        shrink: Some(Shrink {
            part: p.path.clone(),
            partn,
            fs,
            start,
            end,
            size: p.size,
            fs_min,
            min_keep,
            parttype: p
                .parttype
                .clone()
                .ok_or("its partition type is not known")?,
            partuuid: p.partuuid.clone().ok_or("it has no PARTUUID")?,
            name: p.partlabel.clone(),
            flags: p.partflags.clone(),
            label: label(p),
        }),
        max,
        default,
        reason: String::new(),
    };
    let kept = space.kept(default).unwrap_or(p.size);
    space.reason = format!(
        "about half of the free space on \"{}\"; it keeps {} with {} free",
        label(p),
        human_bytes(kept),
        human_bytes(kept.saturating_sub(fs_min))
    );
    Ok(space)
}

/// Why an EFI system partition cannot be shared.
pub fn esp_problem(info: Option<&Result<EspInfo, String>>) -> Option<String> {
    match info {
        None => Some("its EFI system partition could not be inspected (the installer needs root privileges for that)".into()),
        Some(Err(e)) => Some(format!("its EFI system partition could not be read: {e}")),
        Some(Ok(i)) if i.nixos => Some("another NixOS installation boots from its EFI system partition; Rot's boot loader setup would remove that system's boot files".into()),
        Some(Ok(i)) if i.free < ESP_FREE_NEEDED => Some(format!(
            "its EFI system partition has only {} free; {} are needed",
            human_bytes(i.free),
            human_bytes(ESP_FREE_NEEDED)
        )),
        Some(Ok(_)) => None,
    }
}

pub fn spaces(probe: &Probe) -> Spaces {
    let mut out = Spaces::default();
    let storage = &probe.storage;
    for disk in &storage.disks {
        let esp = match inspect::disk_esp(disk) {
            Ok(e) => e,
            Err(why) => {
                if !(disk.dev.removable
                    || disk.dev.hotplug
                    || disk.dev.tran.as_deref() == Some("usb"))
                {
                    out.unusable.push(Unusable {
                        what: disk.identity_line(),
                        why,
                    });
                }
                continue;
            }
        };
        if let Some(why) = esp_problem(probe.inspect.esps.get(&esp.path)) {
            out.unusable.push(Unusable {
                what: disk.identity_line(),
                why,
            });
            continue;
        }
        for r in lsb::free_regions(disk) {
            if let Some(s) = gap_space(disk, esp, r) {
                out.spaces.push(s);
            }
        }
        for p in disk.parts.iter().filter(|p| !inspect::system_partition(p)) {
            if p.size < MIN_TOTAL {
                continue;
            }
            let refused = |why: String| Unusable {
                what: describe(p),
                why,
            };
            if let Some(why) = inspect::shrink_refusal(storage, &probe.inspect.held, p) {
                out.unusable.push(refused(why));
                continue;
            }
            let Some(fs) = ShrinkFs::of(p.fstype.as_deref()) else {
                continue;
            };
            match probe.inspect.fs.get(&p.path) {
                None => out
                    .unusable
                    .push(refused("its file system was not inspected".into())),
                Some(Err(why)) => out.unusable.push(refused(why.clone())),
                Some(Ok(min)) => match shrink_space(disk, esp, p, fs, *min) {
                    Ok(s) => out.spaces.push(s),
                    Err(why) => out.unusable.push(refused(why)),
                },
            }
        }
    }
    out
}

/// The space Rot suggests: plenty of free space first, then the partition that can give
/// the most, then any free space that is large enough.
pub fn suggest(spaces: &[Space]) -> Option<(&Space, String)> {
    let gaps = || spaces.iter().filter(|s| !s.shrinks());
    if let Some(g) = gaps()
        .filter(|s| s.max >= RECOMMENDED_TOTAL)
        .max_by_key(|s| s.max)
    {
        return Some((g, "the largest free space; nothing else changes".into()));
    }
    if let Some(s) = spaces.iter().filter(|s| s.shrinks()).max_by_key(|s| s.max) {
        return Some((s, "the partition that can give the most space".into()));
    }
    gaps()
        .max_by_key(|s| s.max)
        .map(|g| (g, "the largest free space; nothing else changes".into()))
}

/// Systems found next to which Rot is installed, for messages.
pub fn other_systems(probe: &Probe, esp: &str) -> Vec<String> {
    match probe.inspect.esps.get(esp) {
        Some(Ok(i)) => {
            let mut v = Vec::new();
            if i.windows {
                v.push("Windows".to_string());
            }
            v.extend(i.loaders.iter().map(|l| l.title.clone()));
            v
        }
        _ => Vec::new(),
    }
}

/// Bytes for the size typed for a space; the shown default and maximum mean exactly those.
pub fn size_for(sp: &Space, text: &str) -> Option<u64> {
    let t = text.trim();
    if t == gib_text(sp.default) {
        Some(sp.default)
    } else if t == gib_text(sp.max) {
        Some(sp.max)
    } else {
        parse_gib(t)
    }
}

pub fn parse_gib(s: &str) -> Option<u64> {
    let t = s
        .trim()
        .trim_end_matches("GiB")
        .trim_end_matches('G')
        .trim();
    let v: f64 = t.parse().ok()?;
    if !(v.is_finite() && v > 0.0) {
        return None;
    }
    let bytes = (v * GIB as f64).round() as u64;
    Some(align_down(bytes, MIB))
}

pub fn gib_text(bytes: u64) -> String {
    let g = bytes as f64 / GIB as f64;
    if (g - g.round()).abs() < 0.005 {
        format!("{}", g.round() as u64)
    } else {
        format!("{:.1}", (g * 10.0).floor() / 10.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::probe::storage::{assemble, parse_lsblk};

    const NTFS_PART: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";

    /// A 100 GiB disk: ESP 1 MiB-101 MiB, NTFS from 101 MiB to 80 GiB, then free space.
    fn disk() -> Disk {
        let json = format!(
            r#"{{"blockdevices":[
            {{"name":"sda","type":"disk","size":{},"pttype":"gpt","log-sec":512}},
            {{"name":"sda1","type":"part","size":{},"start":2048,"partn":1,"pkname":"sda","parttype":"c12a7328-f81f-11d2-ba4b-00a0c93ec93b","partuuid":"e","fstype":"vfat","log-sec":512}},
            {{"name":"sda2","type":"part","size":{},"start":{},"partn":2,"pkname":"sda","parttype":"{NTFS_PART}","partuuid":"w","fstype":"ntfs","log-sec":512}}]}}"#,
            100 * GIB,
            100 * MIB,
            80 * GIB - 101 * MIB,
            101 * MIB / 512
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
        let gaps = lsb::free_regions(&d);
        assert_eq!(gaps.len(), 2);
        assert!(gap_space(&d, &esp, gaps[0]).is_none());
        let gap = gap_space(&d, &esp, gaps[1]).unwrap();
        assert_eq!(gap.start, 80 * GIB / 512);
        assert_eq!(gap.max, 20 * GIB - MIB);
        let l = gap.layout(gap.max).unwrap();
        assert_eq!(l.xboot, (gap.start, gap.start + GIB / 512 - 1));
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
        assert_eq!(new_end + 1, l.xboot.0);
        assert!((new_end + 1 - sh.start) * 512 >= sh.min_keep);
        assert_eq!(l.xboot.0 % (MIB / 512), 0);

        let full = shrink_space(&d, &esp, ntfs, ShrinkFs::Ntfs, 75 * GIB);
        assert!(full.unwrap_err().contains("too full"));
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_gib("60"), Some(60 * GIB));
        assert_eq!(parse_gib(" 41.5 GiB"), Some(41 * GIB + 512 * MIB));
        assert_eq!(parse_gib("0"), None);
        assert_eq!(parse_gib("x"), None);
        assert_eq!(gib_text(60 * GIB), "60");
        assert_eq!(gib_text(60 * GIB + 999 * MIB), "60.9");
    }
}
