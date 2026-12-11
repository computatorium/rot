use rot_sys::hw::system::Platform;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::alongside::{self, BOOT_SIZE, MIN_ROOT, RECOMMENDED_ROOT};
use crate::discover::{Firmware, Snapshot};
use crate::inspect::{EspInfo, Loader, ShrinkFs};
use crate::lsblk::{self, BlockDev, Disk, FreeRegion, gpt};
use crate::refusal::Refusal;
use crate::request::{AlongsideTarget, EspChoice, Filesystem, Ids, Mode, Request, Swap, fat_uuid};
use crate::risk::{self, Risk};
use crate::safety;
use crate::units::{GIB, MIB, align_down};
use crate::verify::{CreatedCheck, DiskCheck, PartCheck};
use rot_core::fmt;

pub const PLAN_SCHEMA: u32 = 5;
pub const ESP_SIZE: u64 = GIB;
pub const MIN_ESP: u64 = 256 * MIB;
pub const BIOS_BOOT_SIZE: u64 = MIB;
pub const MAPPER: &str = "cryptroot";
pub const ROOT_LABEL: &str = "rot";
pub const ESP_LABEL: &str = "ESP";
pub const BOOT_LABEL: &str = "ROTBOOT";
pub const BIOS_BOOT_FS_LABEL: &str = "rotboot";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Esp,

    Boot,

    BiosBoot,
    Root,
}

impl Role {
    pub fn id(self) -> &'static str {
        match self {
            Role::Esp => "esp",
            Role::Boot => "boot",
            Role::BiosBoot => "bios-boot",
            Role::Root => "root",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskIdentity {
    pub id: String,
    pub path: String,
    pub kname: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub wwn: Option<String>,
    pub size: u64,
    pub log_sec: u64,
    pub phy_sec: u64,
    pub pttype: Option<String>,
    pub ptuuid: Option<String>,
    pub read_only: bool,
    pub removable: bool,
    pub partitions: Vec<PartIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartIdentity {
    pub path: String,
    pub partn: Option<u32>,
    pub partuuid: Option<String>,
    pub parttype: Option<String>,
    pub fstype: Option<String>,
    pub start512: Option<u64>,
    pub size: u64,

    pub in_use: Vec<String>,
    pub held: bool,
}

impl DiskIdentity {
    pub fn of(disk: &Disk, snap: &Snapshot) -> DiskIdentity {
        let d = &disk.dev;
        DiskIdentity {
            id: disk.stable_id(),
            path: d.path.clone(),
            kname: d.kname.clone(),
            model: d.model.clone(),
            serial: d.serial.clone(),
            wwn: d.wwn.clone(),
            size: d.size,
            log_sec: disk.log_sec(),
            phy_sec: disk.phy_sec(),
            pttype: d.pttype.clone(),
            ptuuid: d.ptuuid.clone(),
            read_only: d.read_only,
            removable: d.removable || d.hotplug,
            partitions: disk
                .parts
                .iter()
                .map(|p| PartIdentity {
                    path: p.path.clone(),
                    partn: p.partn,
                    partuuid: p.partuuid.clone(),
                    parttype: p.parttype.clone(),
                    fstype: p.fstype.clone(),
                    start512: p.start512,
                    size: p.size,
                    in_use: snap.storage.partition_busy(p),
                    held: snap.inspection.held.contains_key(&p.path),
                })
                .collect(),
        }
    }

    pub fn line(&self) -> String {
        let unknown = || "not reported".to_string();
        format!(
            "{} ({}, {}, serial {}, WWN {}, {}-byte sectors, partition table {})",
            self.path,
            self.model.clone().unwrap_or_else(unknown),
            crate::units::bytes_both(self.size),
            self.serial.clone().unwrap_or_else(unknown),
            self.wwn.clone().unwrap_or_else(unknown),
            self.log_sec,
            self.ptuuid.clone().unwrap_or_else(|| "none".into())
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableChange {
    pub disk: String,

    pub new_label: Option<String>,

    pub check: DiskCheck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BootLocation {
    Esp,

    Xbootldr,

    BootPartition,

    RootFs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkOp {
    pub disk: String,

    pub path: String,
    pub check: PartCheck,
    pub partn: u32,
    pub partuuid: String,
    pub fs: ShrinkFs,
    pub label: String,

    pub start: u64,
    pub old_sectors: u64,
    pub new_sectors: u64,
    pub new_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPartition {
    pub role: Role,
    pub disk: String,

    pub start: u64,
    pub sectors: u64,
    pub type_guid: String,
    pub partuuid: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Format {
    pub fstype: String,

    pub uuid: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub role: Role,
    pub partuuid: String,

    pub device: String,

    pub fstype: Option<String>,

    pub fs_id: Option<String>,

    pub format: Option<Format>,
    pub created: bool,

    pub start: u64,
    pub bytes: u64,

    pub disk_id: String,
    pub disk_ptuuid: Option<String>,

    pub check: Option<PartCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LuksSpec {
    pub partuuid: String,
    pub device: String,
    pub uuid: String,
    pub mapper: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subvolume {
    pub name: String,

    pub mountpoint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountSpec {
    pub source: String,

    pub target: String,
    pub fstype: String,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapFile {
    pub path: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub schema: u32,
    pub request: Request,
    pub platform: String,
    pub firmware: Firmware,
    pub disks: Vec<DiskIdentity>,
    pub table: Option<TableChange>,
    pub shrink: Option<ShrinkOp>,
    pub new_partitions: Vec<NewPartition>,
    pub volumes: Vec<Volume>,
    pub boot: BootLocation,
    pub esp_loader_conf: bool,
    pub esp_loader_dir: bool,
    pub esp_fallback_free: bool,
    pub chainload: Vec<Loader>,
    pub luks: Option<LuksSpec>,

    pub root_device: String,
    pub root_format: Format,
    pub subvolumes: Vec<Subvolume>,
    pub mounts: Vec<MountSpec>,
    pub swapfile: Option<SwapFile>,
    pub erased: Vec<String>,
    pub kept: Vec<String>,
    pub warnings: Vec<String>,
    pub risks: Vec<Risk>,
}

impl Plan {
    pub fn confirm_word(&self) -> String {
        risk::phrase(&self.risks).unwrap_or_else(|| {
            if !self.erased.is_empty() || self.table.as_ref().is_some_and(|t| t.new_label.is_some())
            {
                "erase".into()
            } else {
                "install".into()
            }
        })
    }

    pub fn digest(&self) -> Result<String, Refusal> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| Refusal::Internal(format!("the plan did not serialize: {e}")))?;
        Ok(Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    pub fn volume(&self, role: Role) -> Option<&Volume> {
        self.volumes.iter().find(|v| v.role == role)
    }

    pub fn referenced_partuuids(&self) -> Vec<String> {
        let set: std::collections::BTreeSet<String> = self
            .volumes
            .iter()
            .filter(|v| !v.created)
            .map(|v| v.partuuid.to_ascii_lowercase())
            .chain(self.shrink.iter().map(|s| s.partuuid.to_ascii_lowercase()))
            .collect();
        set.into_iter().collect()
    }

    pub fn check_for_device(&self, device: &str) -> Option<&PartCheck> {
        self.volumes
            .iter()
            .filter_map(|v| v.check.as_ref())
            .chain(self.shrink.iter().map(|s| &s.check))
            .find(|c| c.path == device)
    }

    pub fn created_check(&self, device: &str) -> Option<CreatedCheck> {
        let t = self.table.as_ref()?;
        let np = self
            .new_partitions
            .iter()
            .find(|p| by_partuuid(&p.partuuid) == device)?;
        let used: std::collections::BTreeSet<u32> = match &t.new_label {
            Some(_) => std::collections::BTreeSet::new(),
            None => self
                .disks
                .iter()
                .filter(|d| d.path == t.disk)
                .flat_map(|d| d.partitions.iter().filter_map(|p| p.partn))
                .collect(),
        };
        let free = (1u32..).filter(|n| !used.contains(n));
        let partn = self
            .new_partitions
            .iter()
            .filter(|p| p.disk == t.disk)
            .zip(free)
            .find(|(p, _)| p.partuuid == np.partuuid)
            .map(|(_, n)| n)?;
        let ls = t.check.log_sec;
        let mut disk = t.check.clone();
        if let Some(guid) = &t.new_label {
            disk.ptuuid = Some(guid.clone());
        }
        Some(CreatedCheck {
            path: device.to_string(),
            partn,
            partuuid: np.partuuid.clone(),
            start512: np.start.checked_mul(ls)? / 512,
            size: np.sectors.checked_mul(ls)?,
            disk,
        })
    }

    pub fn describe(&self) -> Vec<String> {
        let mut v = Vec::new();
        v.push(format!(
            "Mode: {} ({} {}).",
            self.request.mode.name(),
            self.platform,
            self.firmware.id()
        ));
        for d in &self.disks {
            v.push(format!("Disk: {}", d.line()));
        }
        if let Some(t) = &self.table {
            match &t.new_label {
                Some(guid) => {
                    v.push(format!(
                        "ERASE everything on {}: a new GPT partition table (disk GUID {guid}) replaces the current one.",
                        t.disk
                    ));
                    for e in &self.erased {
                        v.push(format!("  destroyed: {e}"));
                    }
                }
                None => v.push(format!(
                    "Add partitions to the existing partition table of {}; no existing partition is moved.",
                    t.disk
                )),
            }
        }
        if let Some(s) = &self.shrink {
            v.push(format!(
                "Shrink {} ({} \"{}\") from {} to {}; its start, files, type, PARTUUID and name are kept.{}",
                s.path,
                s.fs.name(),
                s.label,
                fmt::bytes(s.old_sectors * self.log_sec(&s.disk)),
                fmt::bytes(s.new_bytes),
                if s.fs == ShrinkFs::Ntfs {
                    " Windows checks the file system once at its next start."
                } else {
                    ""
                }
            ));
        }
        for p in &self.new_partitions {
            v.push(format!(
                "Create the {} partition on {}: {} at sector {}, PARTUUID {}.",
                p.role.id(),
                p.disk,
                fmt::bytes(p.sectors * self.log_sec(&p.disk)),
                p.start,
                p.partuuid
            ));
        }
        for vol in &self.volumes {
            match (&vol.format, vol.role) {
                (_, Role::BiosBoot) => {}
                (Some(f), _) => v.push(format!(
                    "Format the {} partition ({}) as {}, label {}, UUID {}.{}",
                    vol.role.id(),
                    vol.device,
                    f.fstype,
                    f.label,
                    f.uuid,
                    if vol.created {
                        ""
                    } else {
                        " Everything on it is erased."
                    }
                )),
                (None, Role::Root) => {}
                (None, _) => v.push(format!(
                    "Keep the {} partition {} without formatting; only Rot's boot files are added.",
                    vol.role.id(),
                    vol.device
                )),
            }
        }
        if let Some(l) = &self.luks {
            v.push(format!(
                "Encrypt the root partition with LUKS2 (UUID {}) using your passphrase; open it as /dev/mapper/{}. TRIM passes through to the disk (stored in the LUKS2 header), so SSDs stay fast; it reveals which blocks are unused, not their contents.",
                l.uuid, l.mapper
            ));
        }
        v.push(format!(
            "Create the root file system on {}: {}, label {}, UUID {}.",
            self.root_device,
            self.root_format.fstype,
            self.root_format.label,
            self.root_format.uuid
        ));
        if !self.subvolumes.is_empty() {
            let s: Vec<String> = self
                .subvolumes
                .iter()
                .map(|s| format!("{} ({})", s.name, s.mountpoint))
                .collect();
            v.push(format!("Btrfs subvolumes: {}.", s.join(", ")));
        }
        match (&self.request.swap, &self.swapfile) {
            (_, Some(f)) => v.push(format!(
                "Swap: a {} swap file at {}.",
                fmt::bytes(f.bytes),
                f.path
            )),
            (Swap::Zram, _) => v.push("Swap: compressed RAM (zram); nothing on disk.".into()),
            _ => v.push("Swap: none.".into()),
        }
        let mounts: Vec<String> = self
            .mounts
            .iter()
            .map(|m| format!("{} at {}", m.source, m.target))
            .collect();
        v.push(format!("Mount {}.", mounts.join(", ")));
        v.push(match self.boot {
            BootLocation::Esp => {
                "Kernels go on the EFI system partition, which belongs to this installation (/boot).".into()
            }
            BootLocation::Xbootldr => "Kernels go on Rot's own boot partition (/boot); only the boot loader is added to the shared EFI system partition (/efi).".into(),
            BootLocation::BootPartition => "Kernels go on Rot's own /boot partition.".into(),
            BootLocation::RootFs => "Kernels stay in /boot on the root file system; nothing but the boot loader is added to the EFI system partition (/efi).".into(),
        });
        for k in &self.kept {
            v.push(format!("Kept unchanged: {k}"));
        }
        for w in &self.warnings {
            v.push(format!("Warning: {w}"));
        }
        for r in &self.risks {
            v.push(format!("CONFIRM: {}", r.describe()));
        }
        v
    }

    pub fn summary(&self) -> String {
        let disk_name = |path: &str| {
            self.disks
                .iter()
                .find(|d| d.path == path)
                .map(|d| {
                    format!(
                        "{} ({})",
                        crate::lsblk::device_name(d.model.as_deref(), &d.path),
                        fmt::bytes(d.size)
                    )
                })
                .unwrap_or_else(|| path.to_string())
        };
        let mut out = Vec::new();
        out.push(match (&self.table, &self.shrink) {
            (Some(t), _) if t.new_label.is_some() => format!("Erases {}.", disk_name(&t.disk)),
            (_, Some(s)) => format!(
                "Shrinks {} to {} and installs Rot in the freed space.",
                s.path,
                fmt::bytes(s.new_bytes)
            ),
            (Some(t), _) => format!("Installs Rot in free space on {}.", disk_name(&t.disk)),
            _ => format!("Installs Rot on {}.", self.root_device),
        });
        let (article, encrypted) = if self.luks.is_some() {
            ("an", "encrypted ")
        } else {
            ("a", "")
        };
        let fs = if self.subvolumes.is_empty() {
            self.root_format.fstype.clone()
        } else {
            format!("{} with snapshots", self.root_format.fstype)
        };
        let created: Vec<String> = self
            .new_partitions
            .iter()
            .filter_map(|p| {
                let size = fmt::bytes(p.sectors * self.log_sec(&p.disk));
                match p.role {
                    Role::Esp | Role::Boot => Some(format!("a {size} boot partition")),
                    Role::Root => Some(format!("{article} {encrypted}{size} system ({fs})")),
                    Role::BiosBoot => None,
                }
            })
            .collect();
        if created.is_empty() {
            out.push(format!("Formats the system as {encrypted}{fs}.",));
        } else {
            out.push(format!("Creates {}.", created.join(" and ")));
        }
        out.push(match (&self.request.swap, &self.swapfile) {
            (_, Some(f)) => format!("Swap: a {} swap file.", fmt::bytes(f.bytes)),
            (Swap::Zram, _) => "Swap: compressed RAM.".into(),
            _ => "Swap: none.".into(),
        });
        out.join(" ")
    }

    fn log_sec(&self, disk: &str) -> u64 {
        self.disks
            .iter()
            .find(|d| d.path == disk)
            .map(|d| d.log_sec)
            .unwrap_or(512)
    }
}

pub fn by_partuuid(u: &str) -> String {
    format!("/dev/disk/by-partuuid/{u}")
}

fn root_type(platform: Platform) -> &'static str {
    match platform {
        Platform::Pc => gpt::ROOT_X86_64,
        Platform::Arm64 | Platform::AppleSilicon => gpt::ROOT_ARM64,
    }
}

struct Layout {
    disks: Vec<DiskIdentity>,
    table: Option<TableChange>,
    shrink: Option<ShrinkOp>,
    new_partitions: Vec<NewPartition>,

    volumes: Vec<Volume>,

    root: Volume,
    boot: BootLocation,
    erased: Vec<String>,

    erased_paths: Vec<String>,
    kept: Vec<String>,
    warnings: Vec<String>,
}

fn find_disk<'a>(snap: &'a Snapshot, id: &str) -> Result<&'a Disk, Refusal> {
    match snap.storage.disks_by_id(id).as_slice() {
        [one] => Ok(one),
        [] => Err(Refusal::DiskNotFound { id: id.into() }),
        _ => Err(Refusal::AmbiguousDisk { id: id.into() }),
    }
}

fn unique_partuuid(snap: &Snapshot, partuuid: &str) -> Result<(), Refusal> {
    let devices = snap.storage.partuuid_devices(partuuid);
    if devices.len() > 1 {
        return Err(Refusal::DuplicatePartuuid {
            partuuid: partuuid.to_ascii_lowercase(),
            devices: devices.join(", "),
        });
    }
    Ok(())
}

fn find_partition<'a>(
    snap: &'a Snapshot,
    partuuid: &str,
) -> Result<(&'a Disk, &'a BlockDev), Refusal> {
    unique_partuuid(snap, partuuid)?;
    snap.storage
        .by_partuuid(partuuid)
        .ok_or_else(|| Refusal::PartitionNotFound {
            partuuid: partuuid.into(),
        })
}

fn check_new_ids(ids: &Ids, snap: &Snapshot) -> Result<(), Refusal> {
    let new = [
        ("disk GUID", ids.disk_guid.clone()),
        ("ESP PARTUUID", ids.esp_partuuid.clone()),
        ("boot PARTUUID", ids.boot_partuuid.clone()),
        ("BIOS boot PARTUUID", ids.bios_boot_partuuid.clone()),
        ("root PARTUUID", ids.root_partuuid.clone()),
        ("LUKS UUID", ids.luks_uuid.clone()),
        ("root file system UUID", ids.root_fs_uuid.clone()),
        ("boot file system UUID", ids.boot_fs_uuid.clone()),
        ("ESP volume id", fat_uuid(&ids.esp_volid)),
        ("boot volume id", fat_uuid(&ids.boot_volid)),
    ];
    for (what, id) in new {
        if let Some((d, used_as)) = snap.storage.id_in_use(&id) {
            return Err(Refusal::IdCollision {
                what: what.into(),
                id,
                device: d.path.clone(),
                used_as: used_as.into(),
            });
        }
    }
    Ok(())
}

fn request_partuuids(req: &Request, snap: &Snapshot) -> Vec<String> {
    let mut v = Vec::new();
    match &req.mode {
        Mode::Manual { root } => v.push(root.clone()),
        Mode::Alongside {
            target: AlongsideTarget::Shrink { partuuid },
            ..
        } => v.push(partuuid.clone()),
        Mode::AppleFree { .. } => v.extend(snap.asahi_esp.clone()),
        _ => {}
    }
    match &req.esp {
        EspChoice::Reuse { partuuid } | EspChoice::Format { partuuid } => v.push(partuuid.clone()),
        EspChoice::Auto => {}
    }
    v
}

fn disk_after(disk: &Disk, new_label: Option<&str>) -> (String, Option<String>) {
    let pt = new_label
        .map(str::to_ascii_lowercase)
        .or_else(|| disk.dev.ptuuid.clone());
    (disk.stable_id_with_ptuuid(pt.as_deref()), pt)
}

fn new_part(
    role: Role,
    disk: &Disk,
    start: u64,
    end: u64,
    type_guid: &str,
    partuuid: &str,
    name: &str,
) -> NewPartition {
    NewPartition {
        role,
        disk: disk.dev.path.clone(),
        start,
        sectors: end + 1 - start,
        type_guid: type_guid.into(),
        partuuid: partuuid.into(),
        name: name.into(),
    }
}

fn part_check(disk: &Disk, p: &BlockDev) -> Result<PartCheck, Refusal> {
    PartCheck::of(disk, p).ok_or_else(|| Refusal::UnsupportedLayout {
        disk: disk.dev.path.clone(),
        detail: format!(
            "the partition entry of {} could not be read completely (number, PARTUUID, start)",
            p.path
        ),
    })
}

fn existing_volume(
    role: Role,
    disk: &Disk,
    p: &BlockDev,
    format: Option<Format>,
) -> Result<Volume, Refusal> {
    let check = part_check(disk, p)?;
    Ok(Volume {
        role,
        partuuid: check.partuuid.clone(),
        device: p.path.clone(),
        fstype: format
            .as_ref()
            .map(|f| f.fstype.clone())
            .or_else(|| p.fstype.clone()),
        fs_id: match &format {
            Some(f) => Some(f.uuid.clone()),
            None => p.uuid.clone(),
        },
        format,
        created: false,
        start: check.start512 * 512,
        bytes: p.size,
        disk_id: disk.stable_id(),
        disk_ptuuid: disk.dev.ptuuid.clone(),
        check: Some(check),
    })
}

fn created_volume(
    np: &NewPartition,
    ls: u64,
    disk: &(String, Option<String>),
    format: Option<Format>,
) -> Volume {
    Volume {
        role: np.role,
        partuuid: np.partuuid.clone(),
        device: by_partuuid(&np.partuuid),
        fstype: format.as_ref().map(|f| f.fstype.clone()),
        fs_id: format.as_ref().map(|f| f.uuid.clone()),
        format,
        created: true,
        start: np.start * ls,
        bytes: np.sectors * ls,
        disk_id: disk.0.clone(),
        disk_ptuuid: disk.1.clone(),
        check: None,
    }
}

fn vfat(volid: &str, label: &str) -> Format {
    Format {
        fstype: "vfat".into(),
        uuid: fat_uuid(volid),
        label: label.into(),
    }
}

fn root_size_warning(bytes: u64) -> Option<String> {
    (bytes < RECOMMENDED_ROOT).then(|| {
        format!(
            "The root partition will be {}; {} or more is recommended for desktops and updates.",
            fmt::bytes(bytes),
            fmt::bytes(RECOMMENDED_ROOT)
        )
    })
}

fn plan_erase(req: &Request, snap: &Snapshot, disk_id: &str) -> Result<Layout, Refusal> {
    if snap.platform == Platform::AppleSilicon {
        return Err(Refusal::Platform(
            "Apple Silicon internal storage has no whole-disk erase path; use the space prepared by the Asahi installer.".into(),
        ));
    }
    if snap.firmware == Firmware::Bios && snap.platform != Platform::Pc {
        return Err(Refusal::Firmware(
            "This ARM64 computer was not started through UEFI; Rot needs UEFI on ARM64.".into(),
        ));
    }
    if !matches!(req.esp, EspChoice::Auto) {
        return Err(Refusal::InvalidRequest(
            "Erasing a disk always creates a new EFI system partition; do not choose one.".into(),
        ));
    }
    if req.size.is_some() {
        return Err(Refusal::InvalidRequest(
            "Erasing a disk uses all of it; a size cannot be chosen.".into(),
        ));
    }
    let disk = find_disk(snap, disk_id)?;
    safety::check_erase_disk(snap, disk)?;
    let ids = &req.ids;
    let path = disk.dev.path.clone();
    let ls = disk.log_sec();
    let align = disk.align();
    let (_, last_usable) = lsblk::usable_range(disk).ok_or_else(|| Refusal::TooSmall {
        what: path.clone(),
        have: disk.dev.size,
        need: MIN_ROOT + ESP_SIZE,
    })?;
    let mut parts = Vec::new();
    let mut volumes = Vec::new();
    let mut next = align;
    let bios = snap.firmware == Firmware::Bios;
    let after = disk_after(disk, Some(&ids.disk_guid));
    if bios {
        let bb = new_part(
            Role::BiosBoot,
            disk,
            next,
            next + BIOS_BOOT_SIZE / ls - 1,
            gpt::BIOS_BOOT,
            &ids.bios_boot_partuuid,
            "bios-boot",
        );
        next += bb.sectors;
        let boot = new_part(
            Role::Boot,
            disk,
            next,
            next + BOOT_SIZE / ls - 1,
            gpt::LINUX_DATA,
            &ids.boot_partuuid,
            "rot-boot",
        );
        next += boot.sectors;
        volumes.push(created_volume(&bb, ls, &after, None));
        volumes.push(created_volume(
            &boot,
            ls,
            &after,
            Some(Format {
                fstype: "ext4".into(),
                uuid: ids.boot_fs_uuid.clone(),
                label: BIOS_BOOT_FS_LABEL.into(),
            }),
        ));
        parts.push(bb);
        parts.push(boot);
    } else {
        let esp = new_part(
            Role::Esp,
            disk,
            next,
            next + ESP_SIZE / ls - 1,
            gpt::ESP,
            &ids.esp_partuuid,
            "ESP",
        );
        next += esp.sectors;
        volumes.push(created_volume(
            &esp,
            ls,
            &after,
            Some(vfat(&ids.esp_volid, ESP_LABEL)),
        ));
        parts.push(esp);
    }
    let root_end = align_down(last_usable + 1, align).saturating_sub(1);
    if root_end <= next || (root_end + 1 - next) * ls < MIN_ROOT {
        return Err(Refusal::TooSmall {
            what: format!("{path} ({})", fmt::bytes(disk.dev.size)),
            have: disk.dev.size,
            need: MIN_ROOT + next * ls,
        });
    }
    let root = new_part(
        Role::Root,
        disk,
        next,
        root_end,
        root_type(snap.platform),
        &ids.root_partuuid,
        ROOT_LABEL,
    );
    let root_bytes = root.sectors * ls;
    let root_vol = created_volume(&root, ls, &after, None);
    parts.push(root);

    let mut warnings: Vec<String> = root_size_warning(root_bytes).into_iter().collect();
    if disk.dev.removable || disk.dev.hotplug || disk.dev.tran.as_deref() == Some("usb") {
        warnings.push(format!("{path} is a removable or hot-pluggable disk."));
    }
    for p in &disk.parts {
        if p.fstype.as_deref() == Some("BitLocker") || p.fstype.as_deref() == Some("crypto_LUKS") {
            warnings.push(format!(
                "{} holds encrypted data ({}); erasing destroys it permanently.",
                p.path,
                p.fstype.as_deref().unwrap_or_default()
            ));
        }
    }
    if bios {
        warnings.push("Legacy BIOS: the disk gets a GPT with a BIOS boot partition for GRUB; some old firmware does not boot from GPT disks.".into());
    }
    let erased = if disk.parts.is_empty() {
        vec![format!("all data on {path}")]
    } else {
        disk.parts.iter().map(BlockDev::describe).collect()
    };
    Ok(Layout {
        disks: vec![DiskIdentity::of(disk, snap)],
        table: Some(TableChange {
            disk: path,
            new_label: Some(ids.disk_guid.clone()),
            check: DiskCheck::of(disk),
        }),
        shrink: None,
        new_partitions: parts,
        volumes,
        root: root_vol,
        boot: if bios {
            BootLocation::BootPartition
        } else {
            BootLocation::Esp
        },
        erased,
        erased_paths: disk.parts.iter().map(|p| p.path.clone()).collect(),
        kept: Vec::new(),
        warnings,
    })
}

fn alongside_space<'a>(
    snap: &'a Snapshot,
    esp: &EspChoice,
    disk_id: &str,
    target: &AlongsideTarget,
) -> Result<(&'a Disk, alongside::Space), Refusal> {
    if snap.platform == Platform::AppleSilicon {
        return Err(Refusal::Platform(
            "On Apple Silicon, install into the space prepared by the Asahi installer.".into(),
        ));
    }
    let disk = find_disk(snap, disk_id)?;
    let sp = alongside::space_for(snap, disk, esp, target)?;
    Ok((disk, sp))
}

fn plan_alongside(
    req: &Request,
    snap: &Snapshot,
    disk_id: &str,
    target: &AlongsideTarget,
) -> Result<Layout, Refusal> {
    let (disk, sp) = alongside_space(snap, &req.esp, disk_id, target)?;
    let (min, auto, max) = sp.bounds();
    let size = req.size.unwrap_or(auto);
    let lay = sp.layout(size).ok_or_else(|| {
        Refusal::InvalidRequest(format!(
            "Rot's size must be a multiple of 1 MiB between {} and {} here.",
            fmt::bytes(min),
            fmt::bytes(max)
        ))
    })?;
    let ids = &req.ids;
    let ls = sp.log_sec;
    let (_, esp) = find_partition(snap, &sp.esp_partuuid)?;
    let boot = new_part(
        Role::Boot,
        disk,
        lay.boot.0,
        lay.boot.1,
        gpt::XBOOTLDR,
        &ids.boot_partuuid,
        "rot-boot",
    );
    let root = new_part(
        Role::Root,
        disk,
        lay.root.0,
        lay.root.1,
        root_type(snap.platform),
        &ids.root_partuuid,
        ROOT_LABEL,
    );
    let root_bytes = root.sectors * ls;
    let after = disk_after(disk, None);
    let shrink_check = match &sp.shrink {
        Some(sh) => {
            unique_partuuid(snap, &sh.partuuid)?;
            let p =
                disk.part_by_partuuid(&sh.partuuid)
                    .ok_or_else(|| Refusal::PartitionNotFound {
                        partuuid: sh.partuuid.clone(),
                    })?;
            Some(part_check(disk, p)?)
        }
        None => None,
    };
    let shrink = match (&sp.shrink, lay.shrink_end, shrink_check) {
        (Some(sh), Some(new_end), Some(check)) => Some(ShrinkOp {
            disk: disk.dev.path.clone(),
            path: sh.path.clone(),
            check,
            partn: sh.partn,
            partuuid: sh.partuuid.clone(),
            fs: sh.fs,
            label: sh.label.clone(),
            start: sh.start,
            old_sectors: sh.end + 1 - sh.start,
            new_sectors: new_end + 1 - sh.start,
            new_bytes: (new_end + 1 - sh.start) * ls,
        }),
        _ => None,
    };
    let mut warnings: Vec<String> = root_size_warning(root_bytes).into_iter().collect();
    if let Some(s) = &shrink {
        warnings.push(format!(
            "Shrinking a file system is safe when it is healthy, but a power cut while {} is resized can damage it. Back up what matters first.",
            s.path
        ));
    }
    if let Some(Ok(info)) = snap.inspection.esps.get(&esp.path) {
        if info.systemd_boot {
            warnings.push("The EFI system partition already has systemd-boot; other systems' entries stay in its menu.".into());
        }
        if info.arch {
            warnings.push("The EFI system partition already has boot files of an Arch Linux installation; check that its entries keep working.".into());
        }
    }
    let kept = disk
        .parts
        .iter()
        .filter(|p| shrink.as_ref().is_none_or(|s| s.path != p.path))
        .map(BlockDev::describe)
        .collect();
    let volumes = vec![
        existing_volume(Role::Esp, disk, esp, None)?,
        created_volume(&boot, ls, &after, Some(vfat(&ids.boot_volid, BOOT_LABEL))),
    ];
    let root_vol = created_volume(&root, ls, &after, None);
    Ok(Layout {
        disks: vec![DiskIdentity::of(disk, snap)],
        table: Some(TableChange {
            disk: disk.dev.path.clone(),
            new_label: None,
            check: DiskCheck::of(disk),
        }),
        shrink,
        new_partitions: vec![boot, root],
        volumes,
        root: root_vol,
        boot: BootLocation::Xbootldr,
        erased: Vec::new(),
        erased_paths: Vec::new(),
        kept,
        warnings,
    })
}

fn plan_manual(req: &Request, snap: &Snapshot, root_partuuid: &str) -> Result<Layout, Refusal> {
    if snap.platform == Platform::AppleSilicon {
        return Err(Refusal::Platform(
            "On Apple Silicon, install into the space prepared by the Asahi installer.".into(),
        ));
    }
    if snap.firmware == Firmware::Bios {
        return Err(Refusal::Firmware(
            "This computer was started in legacy BIOS mode; on BIOS only erasing a whole disk is supported. Enable UEFI boot (and disable CSM) in the firmware settings to use prepared partitions.".into(),
        ));
    }
    if req.size.is_some() {
        return Err(Refusal::InvalidRequest(
            "Prepared partitions are used whole; a size cannot be chosen.".into(),
        ));
    }
    let (esp_partuuid, format_esp) = match &req.esp {
        EspChoice::Auto => {
            return Err(Refusal::InvalidRequest(
                "Choose the EFI system partition to use (reuse or format).".into(),
            ));
        }
        EspChoice::Reuse { partuuid } => (partuuid.as_str(), false),
        EspChoice::Format { partuuid } => (partuuid.as_str(), true),
    };
    if esp_partuuid.eq_ignore_ascii_case(root_partuuid) {
        return Err(Refusal::InvalidRequest(
            "The EFI system partition and the root partition must be different.".into(),
        ));
    }
    let (root_disk, root) = find_partition(snap, root_partuuid)?;
    let (esp_disk, esp) = find_partition(snap, esp_partuuid)?;
    safety::check_partition(snap, root_disk, root)?;
    safety::check_partition(snap, esp_disk, esp)?;
    if let Some(system) = snap.inspection.systems.get(&root.path) {
        return Err(Refusal::HoldsSystem {
            device: root.path.clone(),
            system: system.clone(),
        });
    }
    if root.is_esp_type()
        || [
            gpt::XBOOTLDR,
            gpt::BIOS_BOOT,
            gpt::MS_RESERVED,
            gpt::WINDOWS_RECOVERY,
        ]
        .iter()
        .any(|t| root.parttype_is(t))
    {
        return Err(Refusal::InvalidRequest(format!(
            "{} is a system partition ({}) and cannot be the root partition.",
            root.path,
            root.parttypename.as_deref().unwrap_or("reserved type")
        )));
    }
    if !esp.is_esp_type() {
        return Err(Refusal::Esp {
            device: esp.path.clone(),
            detail: "it is not marked as an EFI system partition (GPT type EF00)".into(),
        });
    }
    if !format_esp && esp.fstype.as_deref() != Some("vfat") {
        return Err(Refusal::Esp {
            device: esp.path.clone(),
            detail: "it has no FAT file system; choose to format it".into(),
        });
    }
    if esp.size < MIN_ESP {
        return Err(Refusal::TooSmall {
            what: format!("The EFI system partition {}", esp.path),
            have: esp.size,
            need: MIN_ESP,
        });
    }
    if root.size < MIN_ROOT {
        return Err(Refusal::TooSmall {
            what: format!("The root partition {}", root.path),
            have: root.size,
            need: MIN_ROOT,
        });
    }
    let mut warnings: Vec<String> = root_size_warning(root.size).into_iter().collect();
    let mut erased = Vec::new();
    if let Some(fs) = &root.fstype {
        warnings.push(format!(
            "{} currently contains a {fs} file system; it will be erased.",
            root.path
        ));
    }
    erased.push(root.describe());
    let mut erased_paths = vec![root.path.clone()];
    let shared = if format_esp {
        erased.push(esp.describe());
        erased_paths.push(esp.path.clone());
        false
    } else {
        alongside::esp_problem(&esp.path, snap.inspection.esps.get(&esp.path))?;
        !matches!(snap.inspection.esps.get(&esp.path), Some(Ok(i)) if !i.shared())
    };

    warnings.push(rootfs_boot_warning(&esp.path, shared, req));
    let mut disks = vec![DiskIdentity::of(root_disk, snap)];
    if esp_disk.dev.path != root_disk.dev.path {
        disks.push(DiskIdentity::of(esp_disk, snap));
    }
    disks.sort_by(|a, b| a.path.cmp(&b.path));
    let kept = [root_disk, esp_disk]
        .iter()
        .flat_map(|d| d.parts.iter())
        .filter(|p| p.path != root.path && !(format_esp && p.path == esp.path))
        .map(BlockDev::describe)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let esp_format = format_esp.then(|| vfat(&req.ids.esp_volid, ESP_LABEL));
    Ok(Layout {
        disks,
        table: None,
        shrink: None,
        new_partitions: Vec::new(),
        volumes: vec![existing_volume(Role::Esp, esp_disk, esp, esp_format)?],
        root: existing_volume(Role::Root, root_disk, root, None)?,
        boot: BootLocation::RootFs,
        erased,
        erased_paths,
        kept,
        warnings,
    })
}

fn rootfs_boot_warning(esp: &str, shared: bool, req: &Request) -> String {
    let mut s = format!(
        "{esp} {}, so Rot mounts it at /efi and keeps its kernels in /boot on the root file system. The boot loader must be able to read {}",
        if shared {
            "is shared with other systems"
        } else {
            "was not created by Rot"
        },
        req.filesystem.id()
    );
    if req.encrypt {
        s.push_str(
            " inside the LUKS2 volume (GRUB can, but only with a PBKDF2 key slot, which is much weaker against brute force than Argon2id, so the passphrase must be long; systemd-boot cannot)",
        );
    } else {
        s.push_str(" (GRUB can; systemd-boot needs an EFI file-system driver for it)");
    }
    s.push('.');
    s
}

pub fn apple_regions(disk: &Disk) -> Result<Vec<FreeRegion>, Refusal> {
    let unsupported = |detail: String| Refusal::UnsupportedLayout {
        disk: disk.dev.path.clone(),
        detail,
    };
    if disk.dev.pttype.as_deref() != Some("gpt") {
        return Err(unsupported("it has no GPT partition table".into()));
    }
    let ls = disk.log_sec();
    let mut parts: Vec<(&BlockDev, (u64, u64))> = Vec::new();
    for p in &disk.parts {
        let r = p.sector_range(ls).ok_or_else(|| {
            unsupported("its partition layout could not be read completely".into())
        })?;
        parts.push((p, r));
    }
    parts.sort_by_key(|(_, r)| r.0);
    let Some((first, _)) = parts.first() else {
        return Err(unsupported(
            "it has no partitions; this is not a prepared Apple disk".into(),
        ));
    };
    if !first.parttype_is(gpt::APPLE_ISC) {
        return Err(unsupported(
            "its first partition is not the iBootSystemContainer; refusing to plan on an unexpected layout".into(),
        ));
    }
    let Some((last, (recovery_start, _))) = parts.last() else {
        return Err(unsupported("it has no partitions".into()));
    };
    if !last.parttype_is(gpt::APPLE_RECOVERY) {
        return Err(unsupported(
            "its last partition is not the RecoveryOSContainer; refusing to plan on an unexpected layout".into(),
        ));
    }
    let macos_end = parts
        .iter()
        .filter(|(p, _)| p.parttype_is(gpt::APPLE_APFS))
        .map(|(_, (_, e))| *e)
        .min()
        .ok_or_else(|| unsupported("no macOS APFS container was found".into()))?;
    let align = disk.align();
    Ok(lsblk::gaps_between(disk)
        .into_iter()
        .filter(|g| g.start > macos_end && g.end < *recovery_start)
        .filter_map(|g| {
            let start = g.start.div_ceil(align) * align;
            (start <= g.end).then_some(FreeRegion { start, end: g.end })
        })
        .collect())
}

struct AppleSpace<'a> {
    disk: &'a Disk,
    esp: &'a BlockDev,
    asahi: &'a str,
    region: FreeRegion,
    avail: u64,
}

fn apple_space<'a>(
    snap: &'a Snapshot,
    esp_choice: &EspChoice,
    region_start: Option<u64>,
) -> Result<AppleSpace<'a>, Refusal> {
    if snap.platform != Platform::AppleSilicon {
        return Err(Refusal::Platform(
            "Installing into Asahi-prepared space is only for Apple Silicon Macs.".into(),
        ));
    }
    let asahi = snap.asahi_esp.as_deref().ok_or_else(|| {
        Refusal::Platform(
            "The Asahi boot chain did not report an EFI system partition. Run the Asahi Linux installer from macOS and choose the UEFI environment only option, then boot this installer through it.".into(),
        )
    })?;
    match esp_choice {
        EspChoice::Auto => {}
        EspChoice::Reuse { partuuid } if partuuid.eq_ignore_ascii_case(asahi) => {}
        EspChoice::Reuse { .. } => {
            return Err(Refusal::InvalidRequest(
                "On Apple Silicon the EFI system partition is the one the Asahi boot chain names."
                    .into(),
            ));
        }
        EspChoice::Format { .. } => {
            return Err(Refusal::InvalidRequest(
                "The Asahi EFI system partition holds the boot chain and is never formatted."
                    .into(),
            ));
        }
    }
    let (disk, esp) = find_partition(snap, asahi)?;
    safety::check_table_disk(snap, disk)?;
    safety::check_partition(snap, disk, esp)?;
    if esp.fstype.as_deref() != Some("vfat") {
        return Err(Refusal::Esp {
            device: esp.path.clone(),
            detail: "it has no FAT file system; rerun the Asahi installer".into(),
        });
    }
    let regions = apple_regions(disk)?;
    let region = match region_start {
        Some(start) => regions.iter().find(|r| r.start == start).copied().ok_or_else(|| {
            Refusal::NoSpace(format!(
                "There is no free region starting at sector {start} between macOS and the recovery container."
            ))
        })?,
        None => regions.iter().max_by_key(|r| r.sectors()).copied().ok_or_else(|| {
            Refusal::NoSpace(format!(
                "No free space was found between macOS and the recovery container on {}. In the Asahi installer, leave free space for another OS, then boot this installer again.",
                disk.dev.path
            ))
        })?,
    };
    let avail = align_down(region.sectors() * disk.log_sec(), MIB);
    Ok(AppleSpace {
        disk,
        esp,
        asahi,
        region,
        avail,
    })
}

pub fn alongside_bounds(
    snap: &Snapshot,
    esp: &EspChoice,
    mode: &Mode,
) -> Result<(u64, u64, u64), Refusal> {
    match mode {
        Mode::Alongside { disk, target } => {
            Ok(alongside_space(snap, esp, disk, target)?.1.bounds())
        }
        Mode::AppleFree { region_start } => {
            let sp = apple_space(snap, esp, *region_start)?;
            Ok((MIN_ROOT, sp.avail, sp.avail))
        }
        _ => Err(Refusal::InvalidRequest(
            "This way of installing has no size to choose.".into(),
        )),
    }
}

fn plan_apple(
    req: &Request,
    snap: &Snapshot,
    region_start: Option<u64>,
) -> Result<Layout, Refusal> {
    let AppleSpace {
        disk,
        esp,
        asahi,
        region,
        avail,
    } = apple_space(snap, &req.esp, region_start)?;
    let ls = disk.log_sec();
    let size = req.size.unwrap_or(avail);
    if !size.is_multiple_of(MIB) || size > avail {
        return Err(Refusal::InvalidRequest(format!(
            "Rot's size must be a multiple of 1 MiB and at most {}.",
            fmt::bytes(avail)
        )));
    }
    if size < MIN_ROOT {
        return Err(Refusal::TooSmall {
            what: "The free space for Rot".into(),
            have: size,
            need: MIN_ROOT,
        });
    }
    if disk.parts.len() + 1 > 128 {
        return Err(Refusal::UnsupportedLayout {
            disk: disk.dev.path.clone(),
            detail: "its partition table has no free entries".into(),
        });
    }
    let root = new_part(
        Role::Root,
        disk,
        region.start,
        region.start + size / ls - 1,
        gpt::ROOT_ARM64,
        &req.ids.root_partuuid,
        ROOT_LABEL,
    );
    let root_bytes = root.sectors * ls;
    let mut warnings: Vec<String> = root_size_warning(root_bytes).into_iter().collect();

    alongside::esp_problem(&esp.path, snap.inspection.esps.get(&esp.path))?;
    let info = match snap.inspection.esps.get(&esp.path) {
        Some(Ok(i)) => i,
        _ => return Err(Refusal::Internal("the Asahi ESP was not inspected".into())),
    };
    let named = esp
        .partuuid
        .as_deref()
        .is_some_and(|u| u.eq_ignore_ascii_case(asahi));
    let boot = if named && !info.foreign(false) {
        if info.free < ASAHI_ESP_FREE {
            warnings.push(format!(
                "The Asahi EFI system partition {} has only {} free; kernels and initramfs images are stored on it ({} or more is recommended).",
                esp.path,
                fmt::bytes(info.free),
                fmt::bytes(ASAHI_ESP_FREE)
            ));
        }
        BootLocation::Esp
    } else {
        warnings.push(rootfs_boot_warning(&esp.path, true, req));
        BootLocation::RootFs
    };
    let after = disk_after(disk, None);
    let root_vol = created_volume(&root, ls, &after, None);
    Ok(Layout {
        disks: vec![DiskIdentity::of(disk, snap)],
        table: Some(TableChange {
            disk: disk.dev.path.clone(),
            new_label: None,
            check: DiskCheck::of(disk),
        }),
        shrink: None,
        new_partitions: vec![root],
        volumes: vec![existing_volume(Role::Esp, disk, esp, None)?],
        root: root_vol,
        boot,
        erased: Vec::new(),
        erased_paths: Vec::new(),
        kept: disk.parts.iter().map(BlockDev::describe).collect(),
        warnings,
    })
}

pub const ASAHI_ESP_FREE: u64 = 256 * MIB;

const PROTECTED_TARGETS: [&str; 17] = [
    "bin", "boot", "dev", "efi", "etc", "home", "lib", "lib64", "opt", "proc", "root", "run",
    "sbin", "srv", "sys", "usr", "var",
];

fn validate_target(target: &str) -> Result<(), Refusal> {
    let bad = !target.starts_with('/')
        || target == "/"
        || target.ends_with('/')
        || target
            .split('/')
            .skip(1)
            .any(|c| c.is_empty() || c == "." || c == "..")
        || target
            .split('/')
            .nth(1)
            .is_some_and(|c| PROTECTED_TARGETS.contains(&c))
        || target
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',');
    if bad {
        return Err(Refusal::InvalidRequest(format!(
            "The target {target:?} must be an absolute directory outside the running system's own directories (for example /mnt)."
        )));
    }
    Ok(())
}

pub const HOME_SUBVOL: &str = "@home";

fn subvolumes(swapfile: bool) -> Vec<Subvolume> {
    let mut v: Vec<Subvolume> = [
        ("@", "/"),
        (HOME_SUBVOL, "/home"),
        ("@log", "/var/log"),
        ("@pkg", "/var/cache/pacman/pkg"),
        ("@snapshots", "/.snapshots"),
    ]
    .iter()
    .map(|(n, m)| Subvolume {
        name: (*n).into(),
        mountpoint: (*m).into(),
    })
    .collect();
    if swapfile {
        v.push(Subvolume {
            name: "@swap".into(),
            mountpoint: "/swap".into(),
        });
    }
    v
}

fn under(target: &str, mp: &str) -> String {
    if mp == "/" {
        target.to_string()
    } else {
        format!("{target}{mp}")
    }
}

fn verify_geometry(snap: &Snapshot, lay: &Layout) -> Result<(), Refusal> {
    if let Some(t) = &lay.table {
        let disk = snap
            .storage
            .disk(&t.disk)
            .ok_or_else(|| Refusal::Internal(format!("{} vanished while planning", t.disk)))?;
        let (first, last) = lsblk::usable_range(disk)
            .ok_or_else(|| Refusal::Internal(format!("{} has no usable range", t.disk)))?;
        let ls = disk.log_sec();
        let mut ranges: Vec<(u64, u64, String)> = Vec::new();
        if t.new_label.is_none() {
            for p in &disk.parts {
                let (s, e) = p
                    .sector_range(ls)
                    .ok_or_else(|| Refusal::Internal(format!("{} has no known range", p.path)))?;
                let e = match &lay.shrink {
                    Some(sh) if sh.path == p.path => {
                        if sh.start != s || sh.new_sectors > sh.old_sectors {
                            return Err(Refusal::Internal(format!(
                                "{} would move or grow",
                                p.path
                            )));
                        }
                        s + sh.new_sectors - 1
                    }
                    _ => e,
                };
                ranges.push((s, e, p.path.clone()));
            }
        }
        for np in lay.new_partitions.iter().filter(|n| n.disk == t.disk) {
            let end = np.start + np.sectors - 1;
            if np.sectors == 0 || np.start < first || end > last {
                return Err(Refusal::Internal(format!(
                    "the new {} partition lies outside the usable area",
                    np.role.id()
                )));
            }
            if !np.start.is_multiple_of(disk.align()) {
                return Err(Refusal::Internal(format!(
                    "the new {} partition is not aligned to 1 MiB",
                    np.role.id()
                )));
            }
            ranges.push((np.start, end, format!("new {}", np.role.id())));
        }
        ranges.sort();
        for w in ranges.windows(2) {
            if let [prev, next] = w
                && next.0 <= prev.1
            {
                return Err(Refusal::Internal(format!(
                    "{} would overlap {}",
                    next.2, prev.2
                )));
            }
        }
    }
    Ok(())
}

fn hazards(snap: &Snapshot, lay: &Layout, mode: &Mode) -> (Vec<Risk>, Vec<String>) {
    let mut risks = Vec::new();
    let mut warnings = Vec::new();
    for path in &lay.erased_paths {
        let Some((_, p)) = snap.storage.partition(path) else {
            continue;
        };
        if !p.is_esp_type() || p.fstype.as_deref() != Some("vfat") {
            continue;
        }
        match snap.inspection.esps.get(path) {
            Some(Ok(info)) => {
                let systems = info.systems();
                if !systems.is_empty() {
                    risks.push(Risk::OtherBootLoaders {
                        esp: path.clone(),
                        systems,
                    });
                }
            }
            _ => warnings.push(format!(
                "The EFI system partition {path} was not inspected, so it is unknown which systems it starts; a system on another disk that it starts no longer starts once it is erased."
            )),
        }
    }
    if !matches!(mode, Mode::Erase { .. }) {
        let volumes: Vec<String> = snap
            .storage
            .all
            .iter()
            .filter(|d| {
                d.fstype.as_deref() == Some("BitLocker") && !lay.erased_paths.contains(&d.path)
            })
            .map(|d| d.path.clone())
            .collect();
        if !volumes.is_empty() {
            risks.push(Risk::BitLocker { volumes });
        }
    }
    for (path, created) in &snap.inspection.interrupted {
        if !lay.erased_paths.contains(path) {
            warnings.push(format!(
                "An interrupted Rot installation (started {created}) is on {path}. `rot-install --uninstall` removes it and its boot entries; erasing its disk removes it too."
            ));
        }
    }
    (risks, warnings)
}

pub fn plan(req: &Request, snap: &Snapshot) -> Result<Plan, Refusal> {
    if snap.efi32 {
        return Err(Refusal::Uefi32);
    }
    if let Some(p) = req.ids.problem() {
        return Err(Refusal::InvalidRequest(format!(
            "Invalid identifiers: {p}."
        )));
    }
    validate_target(&req.target)?;
    if let Some((d, m)) = snap
        .storage
        .mountpoints()
        .find(|(_, m)| *m == req.target || m.starts_with(&format!("{}/", req.target)))
    {
        return Err(Refusal::TargetBusy(format!(
            "{} is already mounted at {m}, inside the target {}. Unmount it first (umount -R {}).",
            d.path, req.target, req.target
        )));
    }
    if req.encrypt
        && snap
            .storage
            .all
            .iter()
            .any(|d| d.name == MAPPER || d.path == format!("/dev/mapper/{MAPPER}"))
    {
        return Err(Refusal::InUse {
            device: format!("/dev/mapper/{MAPPER}"),
            reason: "a device-mapper volume with that name is already open".into(),
        });
    }
    check_new_ids(&req.ids, snap)?;
    for u in request_partuuids(req, snap) {
        unique_partuuid(snap, &u)?;
    }
    let mut lay = match &req.mode {
        Mode::Erase { disk } => plan_erase(req, snap, disk)?,
        Mode::Alongside { disk, target } => plan_alongside(req, snap, disk, target)?,
        Mode::Manual { root } => plan_manual(req, snap, root)?,
        Mode::AppleFree { region_start } => plan_apple(req, snap, *region_start)?,
    };
    verify_geometry(snap, &lay)?;
    let (found, hazard_warnings) = hazards(snap, &lay, &req.mode);
    let risks = risk::missing(found, &req.accept).map_err(|risks| Refusal::Unaccepted { risks })?;
    lay.warnings.extend(hazard_warnings);

    for v in lay.volumes.iter().chain([&lay.root]).filter(|v| !v.created) {
        unique_partuuid(snap, &v.partuuid)?;
    }
    if let Some(s) = &lay.shrink {
        unique_partuuid(snap, &s.partuuid)?;
    }

    if !matches!(req.mode, Mode::Erase { .. }) {
        let erased: Vec<&str> = lay.erased_paths.iter().map(String::as_str).collect();
        for d in &lay.disks {
            let disk = snap
                .storage
                .disk(&d.path)
                .ok_or_else(|| Refusal::Internal(format!("{} vanished while planning", d.path)))?;
            let w = safety::check_ntfs_on_disk(snap, disk, &erased)?;
            lay.warnings.extend(w);
        }
    }

    let ids = &req.ids;
    let fs = req.filesystem;
    let root_bytes = lay.root.bytes;
    let swapfile = match req.swap {
        Swap::File { bytes } => {
            if bytes == 0 || !bytes.is_multiple_of(MIB) || bytes > root_bytes / 2 {
                return Err(Refusal::InvalidRequest(format!(
                    "The swap file must be a multiple of 1 MiB and at most half the root partition ({}).",
                    fmt::bytes(root_bytes / 2)
                )));
            }
            Some(SwapFile {
                path: if fs == Filesystem::Btrfs {
                    "/swap/swapfile".into()
                } else {
                    "/swapfile".into()
                },
                bytes,
            })
        }
        Swap::None | Swap::Zram => None,
    };
    let root_part_device = lay.root.device.clone();
    let luks = req.encrypt.then(|| LuksSpec {
        partuuid: lay.root.partuuid.clone(),
        device: root_part_device.clone(),
        uuid: ids.luks_uuid.clone(),
        mapper: MAPPER.into(),
    });
    let root_device = match &luks {
        Some(l) => format!("/dev/mapper/{}", l.mapper),
        None => root_part_device.clone(),
    };
    let root_format = Format {
        fstype: fs.id().into(),
        uuid: ids.root_fs_uuid.clone(),
        label: ROOT_LABEL.into(),
    };

    let mut root = lay.root;
    root.format = None;
    (root.fstype, root.fs_id) = if req.encrypt {
        (Some("crypto_LUKS".into()), Some(ids.luks_uuid.clone()))
    } else {
        (Some(fs.id().into()), Some(ids.root_fs_uuid.clone()))
    };
    lay.volumes.push(root);

    let subvolumes = if fs == Filesystem::Btrfs {
        subvolumes(swapfile.is_some())
    } else {
        Vec::new()
    };
    let t = req.target.as_str();
    let mut mounts = Vec::new();
    if fs == Filesystem::Btrfs {
        for s in &subvolumes {
            let mut options = vec!["noatime".to_string()];
            if s.name != "@swap" {
                options.push("compress=zstd".into());
            }
            options.push(format!("subvol=/{}", s.name));
            mounts.push(MountSpec {
                source: root_device.clone(),
                target: under(t, &s.mountpoint),
                fstype: "btrfs".into(),
                options,
            });
        }
    } else {
        mounts.push(MountSpec {
            source: root_device.clone(),
            target: t.to_string(),
            fstype: fs.id().into(),
            options: vec!["noatime".into()],
        });
    }
    for v in &lay.volumes {
        let (mp, options) = match v.role {
            Role::BiosBoot | Role::Root => continue,
            Role::Boot => ("/boot", v.fstype.as_deref() == Some("vfat")),

            Role::Esp if lay.boot == BootLocation::Esp => ("/boot", true),
            Role::Esp => ("/efi", true),
        };
        mounts.push(MountSpec {
            source: v.device.clone(),
            target: under(t, mp),
            fstype: v.fstype.clone().unwrap_or_else(|| "vfat".into()),
            options: if options {
                vec!["umask=0077".into()]
            } else {
                Vec::new()
            },
        });
    }

    mounts.sort_by_key(|m| m.target.matches('/').count());

    let shared_esp = (lay.boot != BootLocation::Esp)
        .then(|| {
            lay.volumes
                .iter()
                .find(|v| v.role == Role::Esp && !v.created && v.format.is_none())
        })
        .flatten()
        .and_then(|v| match snap.inspection.esps.get(&v.device) {
            Some(Ok(i)) => Some(i),
            _ => None,
        });
    let esp_loader_conf = shared_esp.is_some_and(|i| !i.loader_conf);
    let esp_loader_dir = shared_esp.is_some_and(|i| !i.loader_dir);
    let esp_fallback_free = shared_esp.is_some_and(|i| !i.fallback);
    let chainload = shared_esp.map(EspInfo::chainload).unwrap_or_default();

    Ok(Plan {
        schema: PLAN_SCHEMA,
        request: req.clone(),
        platform: snap.platform.id().into(),
        firmware: snap.firmware,
        disks: lay.disks,
        table: lay.table,
        shrink: lay.shrink,
        new_partitions: lay.new_partitions,
        volumes: lay.volumes,
        boot: lay.boot,
        esp_loader_conf,
        esp_loader_dir,
        esp_fallback_free,
        chainload,
        luks,
        root_device,
        root_format,
        subvolumes,
        mounts,
        swapfile,
        erased: lay.erased,
        kept: lay.kept,
        warnings: lay.warnings,
        risks,
    })
}
