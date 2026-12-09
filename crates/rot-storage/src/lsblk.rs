//! Block devices from `lsblk --json --bytes --list`: parsing, the disk/partition
//! tree, and free-region arithmetic. Pure; the probe that runs `lsblk` lives in
//! [`crate::discover`].

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::units::human_bytes;

/// Columns requested from lsblk. `START` is in 512-byte units regardless of
/// the logical sector size.
pub const LSBLK_COLUMNS: &str = "NAME,KNAME,PATH,TYPE,SIZE,MODEL,SERIAL,WWN,TRAN,RM,RO,HOTPLUG,\
PTTYPE,PTUUID,PARTUUID,PARTTYPE,PARTTYPENAME,PARTLABEL,PARTFLAGS,PARTN,FSTYPE,UUID,LABEL,MOUNTPOINTS,\
START,PKNAME,LOG-SEC,PHY-SEC";

/// GPT partition type GUIDs (lower case, as normalised by the parser).
pub mod gpt {
    pub const ESP: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
    pub const XBOOTLDR: &str = "bc13c2ff-59e6-4262-a352-b275fd6f7172";
    pub const BIOS_BOOT: &str = "21686148-6449-6e6f-744e-656564454649";
    pub const LINUX_DATA: &str = "0fc63daf-8483-4772-8e79-3d69d8477de4";
    pub const ROOT_X86_64: &str = "4f68bce3-e8cd-4db1-96e7-fbcaf984b709";
    pub const ROOT_ARM64: &str = "b921b045-1df0-41c3-af44-4c6f280d3fae";
    pub const MS_RESERVED: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";
    pub const MS_BASIC_DATA: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
    pub const WINDOWS_RECOVERY: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
    pub const APPLE_APFS: &str = "7c3457ef-0000-11aa-aa11-00306543ecac";
    pub const APPLE_ISC: &str = "69646961-6700-11aa-aa11-00306543ecac";
    pub const APPLE_RECOVERY: &str = "52637672-7900-11aa-aa11-00306543ecac";
}

/// One row of lsblk output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockDev {
    pub name: String,
    pub kname: String,
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub wwn: Option<String>,
    pub tran: Option<String>,
    pub removable: bool,
    pub read_only: bool,
    pub hotplug: bool,
    pub pttype: Option<String>,
    pub ptuuid: Option<String>,
    pub partuuid: Option<String>,
    pub parttype: Option<String>,
    pub parttypename: Option<String>,
    pub partlabel: Option<String>,
    /// GPT attribute bits as lsblk shows them, e.g. 0x8000000000000001.
    pub partflags: Option<String>,
    pub partn: Option<u32>,
    pub fstype: Option<String>,
    pub uuid: Option<String>,
    pub label: Option<String>,
    pub mountpoints: Vec<String>,
    /// Start in 512-byte units (partitions only).
    pub start512: Option<u64>,
    pub pkname: Option<String>,
    pub log_sec: u64,
    pub phy_sec: u64,
}

impl BlockDev {
    pub fn parttype_is(&self, guid: &str) -> bool {
        self.parttype
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case(guid))
    }

    pub fn is_esp_type(&self) -> bool {
        self.parttype_is(gpt::ESP)
    }

    pub fn is_apple_type(&self) -> bool {
        [gpt::APPLE_APFS, gpt::APPLE_ISC, gpt::APPLE_RECOVERY]
            .iter()
            .any(|t| self.parttype_is(t))
    }

    pub fn mounted(&self) -> bool {
        !self.mountpoints.is_empty()
    }

    /// Start and end (inclusive) in logical sectors of the parent disk.
    pub fn sector_range(&self, log_sec: u64) -> Option<(u64, u64)> {
        let start = self.start512? * 512;
        if log_sec == 0
            || !start.is_multiple_of(log_sec)
            || !self.size.is_multiple_of(log_sec)
            || self.size == 0
        {
            return None;
        }
        let s = start / log_sec;
        Some((s, s + self.size / log_sec - 1))
    }

    /// Human label: file system label, partition name, or path.
    pub fn display_label(&self) -> String {
        self.label
            .clone()
            .or_else(|| self.partlabel.clone())
            .unwrap_or_else(|| self.path.clone())
    }

    pub fn describe(&self) -> String {
        let mut parts = vec![self.path.clone(), human_bytes(self.size)];
        if let Some(t) = self.parttypename.as_ref() {
            parts.push(t.clone());
        }
        if let Some(fs) = &self.fstype {
            parts.push(fs.clone());
        }
        if let Some(l) = self.label.as_ref().or(self.partlabel.as_ref()) {
            parts.push(format!("\"{l}\""));
        }
        parts.join(", ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub dev: BlockDev,
    /// Partitions sorted by start.
    pub parts: Vec<BlockDev>,
    /// Reasons the disk is busy (mounted file systems, swap, holders anywhere below it).
    pub busy: Vec<String>,
}

impl Disk {
    pub fn log_sec(&self) -> u64 {
        if self.dev.log_sec == 0 {
            512
        } else {
            self.dev.log_sec
        }
    }

    pub fn phy_sec(&self) -> u64 {
        if self.dev.phy_sec == 0 {
            self.log_sec()
        } else {
            self.dev.phy_sec
        }
    }

    pub fn total_sectors(&self) -> u64 {
        self.dev.size / self.log_sec()
    }

    /// Sectors per MiB, the alignment unit for every partition Rot creates.
    pub fn align(&self) -> u64 {
        (crate::units::MIB / self.log_sec()).max(1)
    }

    /// A key that names this disk independently of enumeration order:
    /// WWN, then serial, then partition-table UUID, then kernel name plus size
    /// (weakest; revalidation still compares every identity field).
    pub fn stable_id(&self) -> String {
        self.stable_id_with_ptuuid(self.dev.ptuuid.as_deref())
    }

    /// [`Disk::stable_id`] as it reads once the partition table UUID is
    /// `ptuuid` (after Rot writes a new partition table).
    pub fn stable_id_with_ptuuid(&self, ptuuid: Option<&str>) -> String {
        let d = &self.dev;
        if let Some(w) = &d.wwn {
            format!("wwn:{w}")
        } else if let Some(s) = &d.serial {
            format!("serial:{s}")
        } else if let Some(p) = ptuuid {
            format!("ptuuid:{}", p.to_ascii_lowercase())
        } else {
            format!("dev:{}:{}", d.kname, d.size)
        }
    }

    pub fn identity_line(&self) -> String {
        let d = &self.dev;
        let mut s = format!(
            "{}  {}  {}",
            d.path,
            d.model.clone().unwrap_or_else(|| "unknown model".into()),
            crate::units::human_bytes_both(d.size)
        );
        if let Some(serial) = &d.serial {
            s.push_str(&format!("  serial {serial}"));
        }
        if let Some(t) = &d.tran {
            s.push_str(&format!("  {t}"));
        }
        if d.removable || d.hotplug {
            s.push_str("  removable");
        }
        s
    }

    pub fn part_by_partuuid(&self, partuuid: &str) -> Option<&BlockDev> {
        self.parts.iter().find(|p| {
            p.partuuid
                .as_deref()
                .is_some_and(|u| u.eq_ignore_ascii_case(partuuid))
        })
    }

    /// Every partition's sector range, or `None` if any is unknown.
    pub fn ranges(&self) -> Option<Vec<(u64, u64)>> {
        let ls = self.log_sec();
        self.parts.iter().map(|p| p.sector_range(ls)).collect()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Storage {
    pub all: Vec<BlockDev>,
    pub disks: Vec<Disk>,
}

impl Storage {
    pub fn disk(&self, path: &str) -> Option<&Disk> {
        self.disks.iter().find(|d| d.dev.path == path)
    }

    pub fn disks_by_id(&self, id: &str) -> Vec<&Disk> {
        self.disks.iter().filter(|d| d.stable_id() == id).collect()
    }

    pub fn partition(&self, path: &str) -> Option<(&Disk, &BlockDev)> {
        self.disks
            .iter()
            .find_map(|d| d.parts.iter().find(|p| p.path == path).map(|p| (d, p)))
    }

    /// The partition with this PARTUUID, only when exactly one device anywhere
    /// in the snapshot carries it (cloned disks share PARTUUIDs).
    pub fn by_partuuid(&self, partuuid: &str) -> Option<(&Disk, &BlockDev)> {
        if self.partuuid_devices(partuuid).len() != 1 {
            return None;
        }
        self.disks
            .iter()
            .find_map(|d| d.part_by_partuuid(partuuid).map(|p| (d, p)))
    }

    /// Paths of every device (partition of any disk, loop or other device)
    /// carrying this PARTUUID, sorted and without repeats.
    pub fn partuuid_devices(&self, partuuid: &str) -> Vec<String> {
        let has = |d: &&BlockDev| {
            d.partuuid
                .as_deref()
                .is_some_and(|u| u.eq_ignore_ascii_case(partuuid))
        };
        let set: BTreeSet<String> = self
            .all
            .iter()
            .chain(self.disks.iter().flat_map(|d| &d.parts))
            .filter(has)
            .map(|d| d.path.clone())
            .collect();
        set.into_iter().collect()
    }

    /// A device whose PARTUUID, partition-table UUID or file-system/LUKS UUID
    /// equals `id` (case-insensitive), with which of them matched.
    pub fn id_in_use(&self, id: &str) -> Option<(&BlockDev, &'static str)> {
        let eq = |v: &Option<String>| v.as_deref().is_some_and(|u| u.eq_ignore_ascii_case(id));
        self.all
            .iter()
            .chain(
                self.disks
                    .iter()
                    .flat_map(|d| std::iter::once(&d.dev).chain(&d.parts)),
            )
            .find_map(|d| {
                if eq(&d.partuuid) {
                    Some((d, "PARTUUID"))
                } else if eq(&d.ptuuid) {
                    Some((d, "partition table UUID"))
                } else if eq(&d.uuid) {
                    Some((d, "UUID"))
                } else {
                    None
                }
            })
    }

    /// Why a partition (or anything stacked on it) is in use: mounts, swap,
    /// device-mapper/RAID holders.
    pub fn partition_busy(&self, part: &BlockDev) -> Vec<String> {
        let mut out = Vec::new();
        for m in &part.mountpoints {
            out.push(mount_reason(&part.path, m));
        }
        let mut stack = vec![part.kname.clone()];
        let mut seen = BTreeSet::new();
        while let Some(k) = stack.pop() {
            if !seen.insert(k.clone()) {
                continue;
            }
            for d in self
                .all
                .iter()
                .filter(|d| d.pkname.as_deref() == Some(k.as_str()))
            {
                out.push(format!(
                    "{} ({}) is active on top of {}",
                    d.path, d.kind, part.path
                ));
                for m in &d.mountpoints {
                    out.push(mount_reason(&d.path, m));
                }
                stack.push(d.kname.clone());
            }
        }
        out
    }

    /// Every mount point of every device.
    pub fn mountpoints(&self) -> impl Iterator<Item = (&BlockDev, &str)> {
        self.all
            .iter()
            .flat_map(|d| d.mountpoints.iter().map(move |m| (d, m.as_str())))
    }

    /// The top-level disk a device belongs to.
    pub fn top_disk_of(&self, kname: &str) -> Option<&Disk> {
        let mut cur = kname.to_string();
        for _ in 0..16 {
            if let Some(d) = self.disks.iter().find(|d| d.dev.kname == cur) {
                return Some(d);
            }
            cur = self.all.iter().find(|d| d.kname == cur)?.pkname.clone()?;
        }
        None
    }
}

fn mount_reason(path: &str, m: &str) -> String {
    if m == "[SWAP]" {
        format!("{path} is in use as swap")
    } else {
        format!("{path} is mounted at {m}")
    }
}

pub fn parse_lsblk(json: &str) -> Result<Vec<BlockDev>> {
    let v: Value = serde_json::from_str(json).context("parsing lsblk output")?;
    let Some(list) = v.get("blockdevices").and_then(Value::as_array) else {
        bail!("lsblk output has no `blockdevices` array");
    };
    let mut out = Vec::new();
    for item in list {
        flatten(item, None, &mut out);
    }
    Ok(out)
}

fn flatten(item: &Value, parent: Option<&str>, out: &mut Vec<BlockDev>) {
    let mut d = parse_one(item);
    if d.pkname.is_none() {
        d.pkname = parent.map(str::to_string);
    }
    let kname = d.kname.clone();
    out.push(d);
    if let Some(children) = item.get("children").and_then(Value::as_array) {
        for c in children {
            flatten(c, Some(&kname), out);
        }
    }
}

fn s(item: &Value, key: &str) -> Option<String> {
    match item.get(key)? {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn n(item: &Value, key: &str) -> Option<u64> {
    match item.get(key)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn b(item: &Value, key: &str) -> bool {
    match item.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "1" || s == "true",
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        _ => false,
    }
}

fn parse_one(item: &Value) -> BlockDev {
    let mountpoints = match item.get("mountpoints") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|m| m.as_str())
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let name = s(item, "name").unwrap_or_default();
    BlockDev {
        kname: s(item, "kname").unwrap_or_else(|| name.clone()),
        path: s(item, "path").unwrap_or_else(|| format!("/dev/{name}")),
        name,
        kind: s(item, "type").unwrap_or_default(),
        size: n(item, "size").unwrap_or(0),
        model: s(item, "model"),
        serial: s(item, "serial"),
        wwn: s(item, "wwn"),
        tran: s(item, "tran"),
        removable: b(item, "rm"),
        read_only: b(item, "ro"),
        hotplug: b(item, "hotplug"),
        pttype: s(item, "pttype"),
        ptuuid: s(item, "ptuuid").map(|u| u.to_ascii_lowercase()),
        partuuid: s(item, "partuuid").map(|u| u.to_ascii_lowercase()),
        parttype: s(item, "parttype").map(|u| u.to_ascii_lowercase()),
        parttypename: s(item, "parttypename"),
        partlabel: s(item, "partlabel"),
        partflags: s(item, "partflags"),
        partn: n(item, "partn").and_then(|v| u32::try_from(v).ok()),
        fstype: s(item, "fstype"),
        uuid: s(item, "uuid"),
        label: s(item, "label"),
        mountpoints,
        start512: n(item, "start"),
        pkname: s(item, "pkname"),
        log_sec: n(item, "log-sec").unwrap_or(512),
        phy_sec: n(item, "phy-sec").unwrap_or(512),
    }
}

/// Build the disk/partition tree. Zram, RAM and loop devices are not disks.
pub fn assemble(all: Vec<BlockDev>) -> Storage {
    let mut children: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, d) in all.iter().enumerate() {
        if let Some(p) = &d.pkname {
            children.entry(p.clone()).or_default().push(i);
        }
    }

    fn busy_reasons(
        all: &[BlockDev],
        children: &BTreeMap<String, Vec<usize>>,
        idx: usize,
        out: &mut Vec<String>,
        depth: usize,
    ) {
        let Some(d) = all.get(idx) else { return };
        for m in &d.mountpoints {
            out.push(mount_reason(&d.path, m));
        }
        if depth > 0 && d.kind != "part" {
            out.push(format!("{} is active on top of it ({})", d.path, d.kind));
        }
        if depth > 8 {
            return;
        }
        if let Some(cs) = children.get(&d.kname) {
            for &c in cs {
                busy_reasons(all, children, c, out, depth + 1);
            }
        }
    }

    let mut disks = Vec::new();
    for (i, d) in all.iter().enumerate() {
        if d.kind != "disk" || d.size == 0 {
            continue;
        }
        if d.kname.starts_with("zram") || d.kname.starts_with("ram") || d.kname.starts_with("loop")
        {
            continue;
        }
        let mut parts: Vec<BlockDev> = children
            .get(&d.kname)
            .into_iter()
            .flatten()
            .filter_map(|&c| all.get(c).cloned())
            .filter(|c| c.kind == "part")
            .collect();
        parts.sort_by_key(|p| p.start512.unwrap_or(u64::MAX));
        let mut busy = Vec::new();
        busy_reasons(&all, &children, i, &mut busy, 0);
        busy.sort();
        busy.dedup();
        disks.push(Disk {
            dev: d.clone(),
            parts,
            busy,
        });
    }
    Storage { all, disks }
}

/// Free region in logical sectors, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreeRegion {
    pub start: u64,
    pub end: u64,
}

impl FreeRegion {
    pub fn sectors(&self) -> u64 {
        self.end + 1 - self.start
    }
}

/// Free regions strictly between partitions (not before the first or after the last).
pub fn gaps_between(disk: &Disk) -> Vec<FreeRegion> {
    let ls = disk.log_sec();
    let mut ranges: Vec<(u64, u64)> = disk
        .parts
        .iter()
        .filter_map(|p| p.sector_range(ls))
        .collect();
    ranges.sort();
    let mut out = Vec::new();
    for w in ranges.windows(2) {
        let [(_, prev_end), (next_start, _)] = *w else {
            continue;
        };
        if next_start > prev_end + 1 {
            out.push(FreeRegion {
                start: prev_end + 1,
                end: next_start - 1,
            });
        }
    }
    out
}

/// First and last usable logical sectors with the standard 128-entry GPT.
pub fn usable_range(disk: &Disk) -> Option<(u64, u64)> {
    let ls = disk.log_sec();
    let table = (128 * 128u64).div_ceil(ls);
    let first = 2 + table;
    let last = disk.total_sectors().checked_sub(2 + table)?;
    (first <= last).then_some((first, last))
}

/// Every unpartitioned region of a GPT disk, including before the first and after the last partition.
pub fn free_regions(disk: &Disk) -> Vec<FreeRegion> {
    let Some((first, last)) = usable_range(disk) else {
        return Vec::new();
    };
    let ls = disk.log_sec();
    free_between(
        first,
        last,
        disk.parts
            .iter()
            .filter_map(|p| p.sector_range(ls))
            .collect(),
    )
}

/// Regions of `first..=last` that no range covers.
pub fn free_between(first: u64, last: u64, mut ranges: Vec<(u64, u64)>) -> Vec<FreeRegion> {
    ranges.sort();
    let mut out = Vec::new();
    let mut next = first;
    for (s, e) in ranges {
        if s > next {
            out.push(FreeRegion {
                start: next,
                end: (s - 1).min(last),
            });
        }
        next = next.max(e + 1);
    }
    if next <= last {
        out.push(FreeRegion {
            start: next,
            end: last,
        });
    }
    out.retain(|r| r.start <= r.end);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_tree_and_busy() {
        let json = r#"{"blockdevices":[
          {"name":"sda","type":"disk","size":1000000000,"log-sec":512,"children":[
            {"name":"sda1","type":"part","size":500000256,"start":2048,"fstype":"crypto_LUKS","children":[
              {"name":"cryptroot","kname":"dm-0","path":"/dev/mapper/cryptroot","type":"crypt","size":480000000,"mountpoints":["/"]}
            ]}
          ]}
        ]}"#;
        let st = assemble(parse_lsblk(json).unwrap());
        assert_eq!(st.disks.len(), 1);
        let d = &st.disks[0];
        assert_eq!(d.parts.len(), 1);
        assert!(d.busy.iter().any(|b| b.contains("mounted at /")));
        assert!(d.busy.iter().any(|b| b.contains("(crypt)")));
        let busy = st.partition_busy(&d.parts[0]);
        assert_eq!(busy.len(), 2);
        assert_eq!(st.top_disk_of("dm-0").unwrap().dev.kname, "sda");
    }

    #[test]
    fn free_between_edges() {
        let r = free_between(34, 1000, vec![(2048, 3000)]);
        assert_eq!(
            r,
            vec![FreeRegion {
                start: 34,
                end: 1000
            }]
        );
        let r = free_between(34, 5000, vec![(100, 200), (150, 300)]);
        assert_eq!(
            r,
            vec![
                FreeRegion { start: 34, end: 99 },
                FreeRegion {
                    start: 301,
                    end: 5000
                }
            ]
        );
    }
}
