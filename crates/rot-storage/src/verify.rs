//! Per-step device verification: immediately before a step changes an
//! existing device, the executor checks that the kernel device the plan names
//! is still the same partition (PARTUUID, number, position, size) on the same
//! disk (identity and partition-table UUID).
//!
//! [`verify_device`] is a pure comparison of a [`DeviceCheck`] recorded in
//! the plan with a [`DeviceProbe`]; [`probe_device`] gathers the probe from
//! sysfs, `blkid -p` and `lsblk` for that single device.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil::read_attr;
use rot_sys::process::Cmd;
use serde::{Deserialize, Serialize};

use crate::lsblk::{self, BlockDev, Disk, LSBLK_COLUMNS};
use crate::refusal::Refusal;

/// Identity of a whole disk as the plan saw it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskCheck {
    pub path: String,
    pub kname: String,
    pub size: u64,
    pub log_sec: u64,
    pub wwn: Option<String>,
    pub serial: Option<String>,
    pub model: Option<String>,
    /// Compared only when `Some` (it is gone after the table is wiped).
    pub ptuuid: Option<String>,
}

impl DiskCheck {
    pub fn of(disk: &Disk) -> DiskCheck {
        let d = &disk.dev;
        DiskCheck {
            path: d.path.clone(),
            kname: d.kname.clone(),
            size: d.size,
            log_sec: disk.log_sec(),
            wwn: d.wwn.clone(),
            serial: d.serial.clone(),
            model: d.model.clone(),
            ptuuid: d.ptuuid.clone(),
        }
    }

    pub fn without_ptuuid(mut self) -> DiskCheck {
        self.ptuuid = None;
        self
    }
}

/// Identity of an existing partition as the plan saw it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartCheck {
    /// Kernel device path the steps use, e.g. `/dev/nvme0n1p3`.
    pub path: String,
    pub kname: String,
    pub partn: u32,
    pub partuuid: String,
    /// Start in 512-byte units.
    pub start512: u64,
    pub size: u64,
    pub disk: DiskCheck,
}

impl PartCheck {
    /// `None` when lsblk did not report everything needed to verify it.
    pub fn of(disk: &Disk, p: &BlockDev) -> Option<PartCheck> {
        Some(PartCheck {
            path: p.path.clone(),
            kname: p.kname.clone(),
            partn: p.partn?,
            partuuid: p.partuuid.clone()?,
            start512: p.start512?,
            size: p.size,
            disk: DiskCheck::of(disk),
        })
    }
}

/// What a step's device must still be.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum DeviceCheck {
    Disk(DiskCheck),
    Partition(PartCheck),
}

impl DeviceCheck {
    pub fn path(&self) -> &str {
        match self {
            DeviceCheck::Disk(d) => &d.path,
            DeviceCheck::Partition(p) => &p.path,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            DeviceCheck::Disk(d) => format!(
                "{} is disk {}{}",
                d.path,
                d.kname,
                d.ptuuid
                    .as_ref()
                    .map(|u| format!(" with partition table {u}"))
                    .unwrap_or_default()
            ),
            DeviceCheck::Partition(p) => format!(
                "{} is partition {} (PARTUUID {}) of {}",
                p.path, p.partn, p.partuuid, p.disk.path
            ),
        }
    }
}

/// What the system reports about one device right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceProbe {
    /// `major:minor` of the device node at the path.
    pub path_devno: Option<String>,
    /// `/sys/class/block/<kname>/dev`.
    pub sysfs_devno: Option<String>,
    /// `/sys/class/block/<kname>/partition` (absent for a whole disk).
    pub partition: Option<u32>,
    /// Name of the sysfs parent of a partition (its disk).
    pub parent_kname: Option<String>,
    /// `/sys/class/block/<kname>/../dev`.
    pub parent_devno: Option<String>,
    /// `blkid -p -o export <path>` (read from the device, not the udev database).
    pub blkid: BTreeMap<String, String>,
    /// `lsblk --nodeps` of the disk (the parent, for a partition).
    pub disk: Option<BlockDev>,
    /// `blkid -p -o export <disk>`.
    pub disk_blkid: BTreeMap<String, String>,
}

fn ieq(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

fn show(v: Option<&str>) -> String {
    v.unwrap_or("nothing").to_string()
}

fn disk_diffs(want: &DiskCheck, probe: &DeviceProbe, d: &mut Vec<String>) {
    let Some(disk) = &probe.disk else {
        d.push(format!("{} could not be read", want.path));
        return;
    };
    if disk.kname != want.kname {
        d.push(format!(
            "the disk is {} now, not {}",
            disk.kname, want.kname
        ));
    }
    if disk.size != want.size {
        d.push(format!("disk size {} -> {}", want.size, disk.size));
    }
    let ls = if disk.log_sec == 0 { 512 } else { disk.log_sec };
    if ls != want.log_sec {
        d.push(format!("logical sector size {} -> {ls}", want.log_sec));
    }
    for (what, a, b) in [
        ("WWN", want.wwn.as_deref(), disk.wwn.as_deref()),
        ("serial", want.serial.as_deref(), disk.serial.as_deref()),
        ("model", want.model.as_deref(), disk.model.as_deref()),
    ] {
        if a != b {
            d.push(format!("disk {what} {} -> {}", show(a), show(b)));
        }
    }
    if let Some(pt) = &want.ptuuid {
        let now = probe.disk_blkid.get("PTUUID").map(String::as_str);
        if !ieq(Some(pt), now) {
            d.push(format!("partition table UUID {pt} -> {}", show(now)));
        }
    }
}

/// Compare a device with what the plan recorded. Pure.
pub fn verify_device(check: &DeviceCheck, probe: &DeviceProbe) -> Result<(), Refusal> {
    let mut d = Vec::new();
    match (&probe.path_devno, &probe.sysfs_devno) {
        (Some(a), Some(b)) if a == b => {}
        (a, b) => d.push(format!(
            "the device node ({}) is not the kernel device ({})",
            show(a.as_deref()),
            show(b.as_deref())
        )),
    }
    match check {
        DeviceCheck::Disk(want) => {
            if probe.partition.is_some() {
                d.push("it is a partition, not a whole disk".into());
            }
            disk_diffs(want, probe, &mut d);
        }
        DeviceCheck::Partition(want) => {
            let b = |k: &str| probe.blkid.get(k).map(String::as_str);
            if probe.partition != Some(want.partn) {
                d.push(format!(
                    "partition number {} -> {}",
                    want.partn,
                    show(probe.partition.map(|n| n.to_string()).as_deref())
                ));
            }
            if probe.parent_kname.as_deref() != Some(want.disk.kname.as_str()) {
                d.push(format!(
                    "it belongs to {}, not {}",
                    show(probe.parent_kname.as_deref()),
                    want.disk.kname
                ));
            }
            if !ieq(b("PART_ENTRY_UUID"), Some(&want.partuuid)) {
                d.push(format!(
                    "PARTUUID {} -> {}",
                    want.partuuid,
                    show(b("PART_ENTRY_UUID"))
                ));
            }
            if b("PART_ENTRY_DISK").is_none()
                || b("PART_ENTRY_DISK") != probe.parent_devno.as_deref()
            {
                d.push(format!(
                    "its partition entry is on disk {}, its parent is {}",
                    show(b("PART_ENTRY_DISK")),
                    show(probe.parent_devno.as_deref())
                ));
            }
            let num = |k: &str| b(k).and_then(|v| v.parse::<u64>().ok());
            if num("PART_ENTRY_NUMBER") != Some(u64::from(want.partn)) {
                d.push(format!(
                    "partition entry number {} -> {}",
                    want.partn,
                    show(b("PART_ENTRY_NUMBER"))
                ));
            }
            if num("PART_ENTRY_OFFSET") != Some(want.start512) {
                d.push(format!(
                    "start {} -> {} (512-byte sectors)",
                    want.start512,
                    show(b("PART_ENTRY_OFFSET"))
                ));
            }
            if num("PART_ENTRY_SIZE").and_then(|s| s.checked_mul(512)) != Some(want.size) {
                d.push(format!(
                    "size {} bytes -> {} 512-byte sectors",
                    want.size,
                    show(b("PART_ENTRY_SIZE"))
                ));
            }
            disk_diffs(&want.disk, probe, &mut d);
        }
    }
    if d.is_empty() {
        Ok(())
    } else {
        Err(Refusal::DeviceChanged {
            device: check.path().to_string(),
            detail: d.join("; "),
        })
    }
}

/// `KEY=value` lines of `blkid -o export`.
pub fn parse_blkid_export(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

fn devno_of_path(path: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let rdev = std::fs::metadata(path).ok()?.rdev();
    let (major, minor) = rot_sys::fsutil::dev_numbers(rdev);
    Some(format!("{major}:{minor}"))
}

fn blkid(path: &str, cancel: &CancelToken) -> Result<BTreeMap<String, String>> {
    let out = Cmd::tool("blkid")?
        .args(["-p", "-o", "export", path])
        .capture(cancel)?;
    // Exit status 2: nothing was found; the map stays empty and the check fails.
    Ok(parse_blkid_export(&out.stdout_str()))
}

fn lsblk_one(path: &str, cancel: &CancelToken) -> Result<Option<BlockDev>> {
    let out = Cmd::tool("lsblk")?
        .args([
            "--json",
            "--bytes",
            "--list",
            "--nodeps",
            "--output",
            LSBLK_COLUMNS,
            path,
        ])
        .run_checked(cancel, "lsblk")?;
    Ok(lsblk::parse_lsblk(&out.stdout_str())?.into_iter().next())
}

/// Read what [`verify_device`] compares, for one device. Read-only.
pub fn probe_device(check: &DeviceCheck, cancel: &CancelToken) -> Result<DeviceProbe> {
    let (path, kname, disk_path) = match check {
        DeviceCheck::Disk(d) => (&d.path, &d.kname, &d.path),
        DeviceCheck::Partition(p) => (&p.path, &p.kname, &p.disk.path),
    };
    let sys = Path::new("/sys/class/block").join(kname);
    let mut probe = DeviceProbe {
        path_devno: devno_of_path(path),
        sysfs_devno: read_attr(sys.join("dev")),
        partition: read_attr(sys.join("partition")).and_then(|v| v.parse().ok()),
        ..Default::default()
    };
    if probe.partition.is_some() {
        probe.parent_kname = std::fs::canonicalize(&sys)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        probe.parent_devno = read_attr(sys.join("..").join("dev"));
        probe.blkid = blkid(path, cancel).context("reading the partition entry")?;
    }
    probe.disk = lsblk_one(disk_path, cancel)?;
    probe.disk_blkid = blkid(disk_path, cancel).context("reading the partition table")?;
    Ok(probe)
}
