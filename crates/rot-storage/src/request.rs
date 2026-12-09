//! What the user asked for: plain data, no references into a snapshot except
//! stable identifiers (disk ids from [`crate::lsblk::Disk::stable_id`],
//! PARTUUIDs, sector positions).

use std::fs::File;
use std::io::Read;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Default mount point of the target system.
pub const DEFAULT_TARGET: &str = "/mnt";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Mode {
    /// New GPT on the whole disk.
    Erase { disk: String },
    /// Next to existing systems: in free space, or in space taken from the end
    /// of an NTFS/ext4 partition that is shrunk first.
    Alongside {
        disk: String,
        target: AlongsideTarget,
    },
    /// Partitions prepared beforehand: the root partition (by PARTUUID) is
    /// formatted; the ESP is chosen with [`EspChoice`].
    Manual { root: String },
    /// Apple Silicon: free space the Asahi installer left; APFS is never touched.
    /// `region_start` is the first logical sector of the chosen free region
    /// (as reported by [`crate::plan::apple_regions`]); `None` takes the largest.
    AppleFree { region_start: Option<u64> },
}

impl Mode {
    pub fn name(&self) -> &'static str {
        match self {
            Mode::Erase { .. } => "erase a disk",
            Mode::Alongside { .. } => "install next to the existing systems",
            Mode::Manual { .. } => "use prepared partitions",
            Mode::AppleFree { .. } => "install into the space prepared by the Asahi installer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AlongsideTarget {
    /// The free region whose first aligned sector is `start` (as reported by
    /// [`crate::alongside::spaces`]).
    Free { start: u64 },
    /// Shrink this partition from its end.
    Shrink { partuuid: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Filesystem {
    /// With subvolumes @, @home, @log, @pkg, @snapshots.
    #[default]
    Btrfs,
    Ext4,
    Xfs,
}

impl Filesystem {
    pub fn id(self) -> &'static str {
        match self {
            Filesystem::Btrfs => "btrfs",
            Filesystem::Ext4 => "ext4",
            Filesystem::Xfs => "xfs",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Swap {
    None,
    /// Compressed RAM swap; nothing on disk.
    #[default]
    Zram,
    /// A swap file of this many bytes (a multiple of 1 MiB) on the root file system.
    File {
        bytes: u64,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum EspChoice {
    /// Erase: create one. Alongside: the disk's only ESP. AppleFree: the ESP the
    /// Asahi boot chain names. Manual: refused (choose explicitly).
    #[default]
    Auto,
    /// Use this existing ESP without formatting it.
    Reuse { partuuid: String },
    /// Format this existing ESP (Manual mode only).
    Format { partuuid: String },
}

/// Identifiers for everything Rot creates, chosen before planning so the plan
/// is deterministic. Unused ones are ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ids {
    pub disk_guid: String,
    pub esp_partuuid: String,
    pub boot_partuuid: String,
    pub bios_boot_partuuid: String,
    pub root_partuuid: String,
    pub luks_uuid: String,
    pub root_fs_uuid: String,
    /// ext4 UUID of the separate /boot on legacy BIOS.
    pub boot_fs_uuid: String,
    /// FAT volume ids, 8 hex digits (`mkfs.vfat -i`).
    pub esp_volid: String,
    pub boot_volid: String,
}

impl Ids {
    /// Fresh random identifiers (reads /dev/urandom).
    pub fn generate() -> Result<Ids> {
        Ok(Ids {
            disk_guid: uuid_v4()?,
            esp_partuuid: uuid_v4()?,
            boot_partuuid: uuid_v4()?,
            bios_boot_partuuid: uuid_v4()?,
            root_partuuid: uuid_v4()?,
            luks_uuid: uuid_v4()?,
            root_fs_uuid: uuid_v4()?,
            boot_fs_uuid: uuid_v4()?,
            esp_volid: fat_volume_id()?,
            boot_volid: fat_volume_id()?,
        })
    }

    /// Why these ids are unusable: malformed or not distinct.
    pub fn problem(&self) -> Option<String> {
        let uuids = [
            ("disk GUID", &self.disk_guid),
            ("ESP PARTUUID", &self.esp_partuuid),
            ("boot PARTUUID", &self.boot_partuuid),
            ("BIOS boot PARTUUID", &self.bios_boot_partuuid),
            ("root PARTUUID", &self.root_partuuid),
            ("LUKS UUID", &self.luks_uuid),
            ("root file system UUID", &self.root_fs_uuid),
            ("boot file system UUID", &self.boot_fs_uuid),
        ];
        for (what, v) in uuids {
            if !is_uuid(v) || v.chars().any(|c| c.is_ascii_uppercase()) {
                return Some(format!("the {what} {v:?} is not a lower-case UUID"));
            }
        }
        for (what, v) in [
            ("ESP volume id", &self.esp_volid),
            ("boot volume id", &self.boot_volid),
        ] {
            if v.len() != 8
                || !v
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
            {
                return Some(format!("the {what} {v:?} is not 8 upper-case hex digits"));
            }
        }
        let mut all: Vec<&String> = uuids.iter().map(|(_, v)| *v).collect();
        all.sort();
        all.dedup();
        if all.len() != uuids.len() || self.esp_volid == self.boot_volid {
            return Some("identifiers must be distinct".into());
        }
        None
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .context("reading /dev/urandom")?;
    Ok(buf)
}

pub fn uuid_v4() -> Result<String> {
    let mut b: [u8; 16] = random_bytes()?;
    if let Some(v) = b.get_mut(6) {
        *v = (*v & 0x0f) | 0x40;
    }
    if let Some(v) = b.get_mut(8) {
        *v = (*v & 0x3f) | 0x80;
    }
    let h: Vec<String> = b.iter().map(|x| format!("{x:02x}")).collect();
    let part = |r: std::ops::Range<usize>| h.get(r).unwrap_or_default().concat();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        part(0..4),
        part(4..6),
        part(6..8),
        part(8..10),
        part(10..16)
    ))
}

/// `mkfs.vfat -i` value, e.g. "1A2B3C4D".
pub fn fat_volume_id() -> Result<String> {
    let b: [u8; 4] = random_bytes()?;
    Ok(b.iter().map(|x| format!("{x:02X}")).collect())
}

/// The UUID blkid shows for a FAT volume id: "1A2B3C4D" -> "1A2B-3C4D".
pub fn fat_uuid(volid: &str) -> String {
    if volid.len() == 8 {
        format!("{}-{}", &volid[0..4], &volid[4..8])
    } else {
        volid.to_string()
    }
}

pub fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Everything the user chose. Serialized into the plan so revalidation can
/// recompute it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub mode: Mode,
    /// Bytes Rot may use (Alongside: boot + root; AppleFree: root), a multiple
    /// of 1 MiB. `None` takes the default for the chosen space. Must be `None`
    /// for Erase and Manual.
    pub size: Option<u64>,
    pub filesystem: Filesystem,
    pub encrypt: bool,
    pub swap: Swap,
    pub esp: EspChoice,
    /// Where the target system is mounted, default `/mnt`.
    pub target: String,
    pub ids: Ids,
}

impl Request {
    /// A request with defaults: btrfs, no encryption, zram, automatic ESP, `/mnt`.
    pub fn new(mode: Mode, ids: Ids) -> Request {
        Request {
            mode,
            size: None,
            filesystem: Filesystem::default(),
            encrypt: false,
            swap: Swap::default(),
            esp: EspChoice::default(),
            target: DEFAULT_TARGET.to_string(),
            ids,
        }
    }
}
