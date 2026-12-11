//! Block devices from `lsblk --json --bytes`; read-only and unprivileged.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::common::cancel::CancelToken;
use crate::common::process::Cmd;

/// `START` is in 512-byte units regardless of the logical sector size.
pub const LSBLK_COLUMNS: &str = "NAME,KNAME,PATH,TYPE,SIZE,MODEL,SERIAL,WWN,TRAN,RM,RO,HOTPLUG,\
PTTYPE,PTUUID,PARTUUID,PARTTYPE,PARTTYPENAME,PARTLABEL,PARTFLAGS,PARTN,FSTYPE,UUID,LABEL,MOUNTPOINTS,\
START,PKNAME,LOG-SEC,PHY-SEC";

pub const GPT_ESP: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
pub const APPLE_APFS: &str = "7c3457ef-0000-11aa-aa11-00306543ecac";
pub const APPLE_ISC: &str = "69646961-6700-11aa-aa11-00306543ecac";
pub const APPLE_RECOVERY: &str = "52637672-7900-11aa-aa11-00306543ecac";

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
    pub fn is_esp_type(&self) -> bool {
        self.parttype
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case(GPT_ESP))
    }

    pub fn parttype_is(&self, guid: &str) -> bool {
        self.parttype
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case(guid))
    }

    pub fn mounted(&self) -> bool {
        !self.mountpoints.is_empty()
    }

    /// Start and end (inclusive) in logical sectors of the parent disk.
    pub fn sector_range(&self, log_sec: u64) -> Option<(u64, u64)> {
        let start = self.start512? * 512;
        if log_sec == 0
            || start % log_sec != 0
            || !self.size.is_multiple_of(log_sec)
            || self.size == 0
        {
            return None;
        }
        let s = start / log_sec;
        Some((s, s + self.size / log_sec - 1))
    }

    pub fn short(&self) -> String {
        let mut parts = vec![
            self.path.clone(),
            crate::common::units::human_bytes(self.size),
        ];
        if let Some(fs) = &self.fstype {
            parts.push(fs.clone());
        }
        if let Some(l) = self.label.as_ref().or(self.partlabel.as_ref()) {
            parts.push(format!("\"{l}\""));
        }
        parts.join("  ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub dev: BlockDev,
    pub parts: Vec<BlockDev>,
    /// Reasons the disk is busy (mounted file systems, swap, holders).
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

    pub fn total_sectors(&self) -> u64 {
        self.dev.size / self.log_sec()
    }

    pub fn identity_line(&self) -> String {
        let d = &self.dev;
        let mut s = format!(
            "{}  {}",
            d.path,
            d.model.clone().unwrap_or_else(|| "unknown model".into())
        );
        s.push_str(&format!(
            "  {}",
            crate::common::units::human_bytes_both(d.size)
        ));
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

    pub fn partition(&self, path: &str) -> Option<(&Disk, &BlockDev)> {
        self.disks
            .iter()
            .find_map(|d| d.parts.iter().find(|p| p.path == path).map(|p| (d, p)))
    }

    pub fn by_partuuid(&self, partuuid: &str) -> Option<(&Disk, &BlockDev)> {
        self.disks
            .iter()
            .find_map(|d| d.part_by_partuuid(partuuid).map(|p| (d, p)))
    }
}

pub fn lsblk(device: Option<&str>, cancel: &CancelToken) -> Result<Vec<BlockDev>> {
    let mut cmd =
        Cmd::tool("lsblk")?.args(["--json", "--bytes", "--list", "--output", LSBLK_COLUMNS]);
    if let Some(d) = device {
        cmd = cmd.arg(d);
    }
    let out = cmd.timeout(30)?.run_checked(cancel, "lsblk")?;
    parse_lsblk(&out.stdout_str())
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
        let d = &all[idx];
        for m in &d.mountpoints {
            if m == "[SWAP]" {
                out.push(format!("{} is in use as swap", d.path));
            } else {
                out.push(format!("{} is mounted at {m}", d.path));
            }
        }
        if depth > 0
            && matches!(
                d.kind.as_str(),
                "crypt"
                    | "lvm"
                    | "dm"
                    | "md"
                    | "raid0"
                    | "raid1"
                    | "raid4"
                    | "raid5"
                    | "raid6"
                    | "raid10"
            )
        {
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
            .map(|&c| all[c].clone())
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

/// Free region between partitions in logical sectors, inclusive.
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

/// Space before the first and after the last partition is not reported.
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
        let (_, prev_end) = w[0];
        let (next_start, _) = w[1];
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
