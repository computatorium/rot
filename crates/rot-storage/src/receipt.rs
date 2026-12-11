use std::path::{Component, Path};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::discover::{Firmware, Snapshot};
use crate::plan::{Plan, Role};

pub const RECEIPT_SCHEMA: u32 = 3;
pub const RECEIPT_PATH: &str = "/var/lib/rot/receipt.toml";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema: u32,
    pub state: ReceiptState,
    pub rot_version: String,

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReceiptState {
    Installing,
    Installed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptPartition {
    pub partuuid: String,
    pub role: Role,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fstype: Option<String>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs_id: Option<String>,

    pub disk_id: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ptuuid: Option<String>,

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

    #[serde(default)]
    pub paths_written: Vec<String>,
}

pub const RECOVERY_DIR: &str = "rot";

pub const FALLBACK_LOADERS: [&str; 2] = ["BOOTX64.EFI", "BOOTAA64.EFI"];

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

    if parts.join("/") != path {
        return false;
    }
    match parts.as_slice() {
        ["EFI", "rot", _, ..] => true,
        [dir] => *dir == RECOVERY_DIR,
        ["loader", "entries", name] => name.starts_with("rot"),
        ["loader", "loader.conf" | "random-seed"] => true,
        ["EFI", "BOOT", name] => FALLBACK_LOADERS.contains(name),
        _ => false,
    }
}

impl Receipt {
    pub fn from_plan(
        plan: &Plan,
        state: ReceiptState,
        rot_version: &str,
        created: &str,
    ) -> Receipt {
        Receipt {
            schema: RECEIPT_SCHEMA,
            state,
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
                "the receipt names {bad:?} as written on the EFI system partition; only relative paths under EFI/rot/, loader/entries/rot*, loader/loader.conf, loader/random-seed, EFI/BOOT/BOOT*.EFI or the {RECOVERY_DIR} directory are accepted"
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
        let text = rot_sys::fsutil::read_capped(path, rot_sys::fsutil::READ_OPT_MAX)?;
        Self::from_toml(&text).with_context(|| format!("in {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        rot_sys::fsutil::atomic_write(path, self.to_toml()?.as_bytes(), 0o644)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedResource {
    Partition {
        partuuid: String,

        path: String,
        role: Role,
        fstype: Option<String>,
        created_by_rot: bool,
    },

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
            && (p.fstype == rp.fstype || (rp.created_by_rot && p.fstype.is_none()))
            && (ieq(p.uuid.as_deref(), rp.fs_id.as_deref())
                || (rp.created_by_rot && p.uuid.is_none()));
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
