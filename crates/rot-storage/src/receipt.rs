//! The installation receipt (`/var/lib/rot/receipt.toml`): what Rot created or
//! used, so that removal touches only resources the receipt names *and*
//! rediscovery confirms. Contains no secrets.

use std::path::{Component, Path};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::discover::{Firmware, Snapshot};
use crate::plan::{Plan, Role};

pub const RECEIPT_SCHEMA: u32 = 2;
pub const RECEIPT_PATH: &str = "/var/lib/rot/receipt.toml";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema: u32,
    pub rot_version: String,
    /// Timestamp supplied by the caller (this crate reads no clock).
    pub created: String,
    pub platform: String,
    pub firmware: Firmware,
    #[serde(default)]
    pub partitions: Vec<ReceiptPartition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub luks: Option<ReceiptLuks>,
    #[serde(default)]
    pub subvolumes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub esp: Option<ReceiptEsp>,
    #[serde(default)]
    pub boot_entries: Vec<String>,
    #[serde(default)]
    pub packages: Vec<String>,
}

/// A partition Rot created or used. Every field must match the running
/// system before the partition counts as Rot's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptPartition {
    pub partuuid: String,
    pub role: Role,
    /// Signature lsblk reports on the partition (`crypto_LUKS` for an
    /// encrypted root); absent for a BIOS boot partition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,
    /// File system UUID, LUKS UUID or FAT volume id (`ABCD-EF01`) of that signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_id: Option<String>,
    /// [`crate::lsblk::Disk::stable_id`] of the disk.
    pub disk_id: String,
    /// Partition-table UUID of the disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptuuid: Option<String>,
    /// Start and size in bytes.
    pub start: u64,
    pub size: u64,
    pub created_by_rot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptLuks {
    pub partuuid: String,
    pub uuid: String,
    pub mapper: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptEsp {
    pub partuuid: String,
    /// Paths relative to the ESP root that Rot wrote (filled by the
    /// bootloader setup); each must pass [`esp_path_ok`].
    #[serde(default)]
    pub paths_written: Vec<String>,
}

/// A path Rot may record as written on an ESP: relative, plain components
/// only, and under `EFI/rot/` or a `loader/entries/rot*` entry.
pub fn esp_path_ok(path: &str) -> bool {
    if path.is_empty() || path.contains(['\\', '\0']) {
        return false;
    }
    let mut parts = Vec::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(n) => match n.to_str() {
                Some(s) => parts.push(s),
                None => return false,
            },
            _ => return false,
        }
    }
    // `Path::components` drops `.` and repeated or trailing slashes; require
    // the text to be exactly the normal components joined.
    if parts.join("/") != path {
        return false;
    }
    match parts.as_slice() {
        ["EFI", "rot", _, ..] => true,
        ["loader", "entries", name] => name.starts_with("rot"),
        _ => false,
    }
}

impl Receipt {
    /// The storage part of a receipt for an executed plan. Boot entries, ESP
    /// paths and packages are added by later installation stages.
    pub fn from_plan(plan: &Plan, rot_version: &str, created: &str) -> Receipt {
        Receipt {
            schema: RECEIPT_SCHEMA,
            rot_version: rot_version.into(),
            created: created.into(),
            platform: plan.platform.clone(),
            firmware: plan.firmware,
            partitions: plan
                .volumes
                .iter()
                .map(|v| ReceiptPartition {
                    partuuid: v.partuuid.clone(),
                    role: v.role,
                    fstype: v.fstype.clone(),
                    fs_id: v.fs_id.clone(),
                    disk_id: v.disk_id.clone(),
                    ptuuid: v.disk_ptuuid.clone(),
                    start: v.start,
                    size: v.bytes,
                    created_by_rot: v.created,
                })
                .collect(),
            luks: plan.luks.as_ref().map(|l| ReceiptLuks {
                partuuid: l.partuuid.clone(),
                uuid: l.uuid.clone(),
                mapper: l.mapper.clone(),
            }),
            subvolumes: plan.subvolumes.iter().map(|s| s.name.clone()).collect(),
            esp: plan.volume(Role::Esp).map(|e| ReceiptEsp {
                partuuid: e.partuuid.clone(),
                paths_written: Vec::new(),
            }),
            boot_entries: Vec::new(),
            packages: Vec::new(),
        }
    }

    /// Schema and recorded ESP paths are valid.
    pub fn validate(&self) -> Result<()> {
        if self.schema != RECEIPT_SCHEMA {
            bail!(
                "receipt schema {} is not supported (expected {RECEIPT_SCHEMA})",
                self.schema
            );
        }
        if let Some(esp) = &self.esp
            && let Some(bad) = esp.paths_written.iter().find(|p| !esp_path_ok(p))
        {
            bail!(
                "the receipt names {bad:?} as written on the EFI system partition; only relative paths under EFI/rot/ or loader/entries/rot* are accepted"
            );
        }
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String> {
        self.validate()?;
        toml::to_string_pretty(self).context("serializing the receipt")
    }

    pub fn from_toml(text: &str) -> Result<Receipt> {
        let r: Receipt = toml::from_str(text).context("parsing the receipt")?;
        r.validate()?;
        Ok(r)
    }

    pub fn load(path: &Path) -> Result<Receipt> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_toml(&text).with_context(|| format!("in {}", path.display()))
    }

    /// Atomic write, mode 0644.
    pub fn save(&self, path: &Path) -> Result<()> {
        rot_sys::fsutil::atomic_write(path, self.to_toml()?.as_bytes(), 0o644)
    }
}

/// A resource the receipt names and the current system confirms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedResource {
    Partition {
        partuuid: String,
        /// Current kernel path.
        path: String,
        role: Role,
        fstype: Option<String>,
        created_by_rot: bool,
    },
    /// Files Rot wrote on a confirmed ESP.
    EspPaths {
        partuuid: String,
        paths: Vec<String>,
    },
}

fn ieq(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        _ => false,
    }
}

/// Only resources the receipt names AND rediscovery confirms: a partition
/// counts when exactly one device carries its PARTUUID and that partition
/// matches every recorded field (disk identity and partition-table UUID,
/// start, size, signature and its UUID). ESP paths count only if their ESP is
/// confirmed and each path is valid. Subvolumes, boot entries and packages
/// are not confirmable from a snapshot and are never returned.
pub fn ownership_check(receipt: &Receipt, snap: &Snapshot) -> Vec<OwnedResource> {
    let mut out = Vec::new();
    for rp in &receipt.partitions {
        if snap.storage.partuuid_devices(&rp.partuuid).len() != 1 {
            continue;
        }
        let Some((disk, p)) = snap.storage.by_partuuid(&rp.partuuid) else {
            continue;
        };
        let matches = disk.stable_id() == rp.disk_id
            && ieq(disk.dev.ptuuid.as_deref(), rp.ptuuid.as_deref())
            && p.start512.and_then(|s| s.checked_mul(512)) == Some(rp.start)
            && p.size == rp.size
            && p.fstype == rp.fstype
            && ieq(p.uuid.as_deref(), rp.fs_id.as_deref());
        if !matches {
            continue;
        }
        out.push(OwnedResource::Partition {
            partuuid: rp.partuuid.clone(),
            path: p.path.clone(),
            role: rp.role,
            fstype: rp.fstype.clone(),
            created_by_rot: rp.created_by_rot,
        });
    }
    if let Some(esp) = &receipt.esp {
        let confirmed = out.iter().any(|r| {
            matches!(r, OwnedResource::Partition { partuuid, role: Role::Esp, .. }
                if partuuid.eq_ignore_ascii_case(&esp.partuuid))
        });
        let paths: Vec<String> = esp
            .paths_written
            .iter()
            .filter(|p| esp_path_ok(p))
            .cloned()
            .collect();
        if confirmed && !paths.is_empty() {
            out.push(OwnedResource::EspPaths {
                partuuid: esp.partuuid.clone(),
                paths,
            });
        }
    }
    out
}
