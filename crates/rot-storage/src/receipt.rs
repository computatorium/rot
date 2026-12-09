//! The installation receipt (`/var/lib/rot/receipt.toml`): what Rot created or
//! used, so that removal touches only resources the receipt names *and*
//! rediscovery confirms. Contains no secrets.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::discover::{Firmware, Snapshot};
use crate::plan::{Plan, Role};

pub const RECEIPT_SCHEMA: u32 = 1;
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptPartition {
    pub partuuid: String,
    pub role: Role,
    /// Signature lsblk reports on the partition (`crypto_LUKS` for an
    /// encrypted root); absent for a BIOS boot partition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,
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
    /// Paths relative to the ESP root that Rot wrote (filled by the bootloader setup).
    #[serde(default)]
    pub paths_written: Vec<String>,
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

    pub fn to_toml(&self) -> Result<String> {
        toml::to_string_pretty(self).context("serializing the receipt")
    }

    pub fn from_toml(text: &str) -> Result<Receipt> {
        let r: Receipt = toml::from_str(text).context("parsing the receipt")?;
        if r.schema != RECEIPT_SCHEMA {
            bail!(
                "receipt schema {} is not supported (expected {RECEIPT_SCHEMA})",
                r.schema
            );
        }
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

/// Only resources the receipt names AND rediscovery confirms: a partition
/// counts when a partition with the same PARTUUID exists and reports the same
/// file-system signature. ESP paths count only if their ESP is confirmed.
/// Subvolumes, boot entries and packages are not confirmable from a snapshot
/// and are never returned.
pub fn ownership_check(receipt: &Receipt, snap: &Snapshot) -> Vec<OwnedResource> {
    let mut out = Vec::new();
    for rp in &receipt.partitions {
        let Some((_, p)) = snap.storage.by_partuuid(&rp.partuuid) else {
            continue;
        };
        if p.fstype != rp.fstype {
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
        if confirmed && !esp.paths_written.is_empty() {
            out.push(OwnedResource::EspPaths {
                partuuid: esp.partuuid.clone(),
                paths: esp.paths_written.clone(),
            });
        }
    }
    out
}
