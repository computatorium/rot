//! The planner: `plan(&Request, &Snapshot) -> Result<Plan, Refusal>`.
//!
//! Pure and deterministic: no I/O, no clock, no randomness. Every identifier
//! for something new comes from [`Request::ids`].

use rot_sys::hw::system::Platform;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::alongside::{self, BOOT_SIZE, MIN_ROOT, RECOMMENDED_ROOT};
use crate::discover::{Firmware, Snapshot};
use crate::inspect::ShrinkFs;
use crate::lsblk::{self, BlockDev, Disk, FreeRegion, gpt};
use crate::refusal::Refusal;
use crate::request::{EspChoice, Filesystem, Mode, Request, Swap, fat_uuid};
use crate::safety;
use crate::units::{GIB, MIB, align_down, human_bytes};

pub const PLAN_SCHEMA: u32 = 1;
pub const ESP_SIZE: u64 = GIB;
pub const MIN_ESP: u64 = 256 * MIB;
pub const BIOS_BOOT_SIZE: u64 = MIB;
pub const MAPPER: &str = "cryptroot";
pub const ROOT_LABEL: &str = "rot";
pub const ESP_LABEL: &str = "ESP";
pub const BOOT_LABEL: &str = "ROTBOOT";
pub const BIOS_BOOT_FS_LABEL: &str = "rotboot";

/// What a partition is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Esp,
    /// XBOOTLDR next to a shared ESP, or the separate /boot on legacy BIOS.
    Boot,
    /// GRUB's BIOS boot partition (no file system).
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

/// Every identity field of a disk the plan touches, plus the partitions it
/// has. Included in the digest; compared again before execution.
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
    /// Mounts, swap and stacked devices (see [`lsblk::Storage::partition_busy`]).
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
            crate::units::human_bytes_both(self.size),
            self.serial.clone().unwrap_or_else(unknown),
            self.wwn.clone().unwrap_or_else(unknown),
            self.log_sec,
            self.ptuuid.clone().unwrap_or_else(|| "none".into())
        )
    }
}

/// How the partition table of `disk` changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableChange {
    pub disk: String,
    /// `Some(guid)`: a new GPT replaces everything. `None`: partitions are appended.
    pub new_label: Option<String>,
}

/// A partition shrunk from its end; its start, type, PARTUUID, name and attributes stay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShrinkOp {
    pub disk: String,
    pub path: String,
    pub partn: u32,
    pub partuuid: String,
    pub fs: ShrinkFs,
    pub label: String,
    /// Logical sectors.
    pub start: u64,
    pub old_sectors: u64,
    pub new_sectors: u64,
    pub new_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPartition {
    pub role: Role,
    pub disk: String,
    /// Logical sectors.
    pub start: u64,
    pub sectors: u64,
    pub type_guid: String,
    pub partuuid: String,
    pub name: String,
}

/// A file system to create.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Format {
    /// `vfat`, `ext4`, `btrfs` or `xfs`.
    pub fstype: String,
    /// The UUID blkid will report (for vfat, the `ABCD-EF01` form).
    pub uuid: String,
    pub label: String,
}

/// A partition Rot uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub role: Role,
    pub partuuid: String,
    /// Stable device path (`/dev/disk/by-partuuid/...`).
    pub device: String,
    /// The partition's signature after installation (`crypto_LUKS` for an encrypted root).
    pub fstype: Option<String>,
    /// `None`: kept as it is.
    pub format: Option<Format>,
    pub created: bool,
    pub bytes: u64,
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
    /// Mount point inside the target system.
    pub mountpoint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountSpec {
    pub source: String,
    /// Absolute path on the live system (under the request's target).
    pub target: String,
    pub fstype: String,
    pub options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapFile {
    /// Path inside the target system.
    pub path: String,
    pub bytes: u64,
}

/// A reviewed, digest-bound description of every change.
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
    pub luks: Option<LuksSpec>,
    /// The device the root file system is created on (the LUKS mapping if encrypted).
    pub root_device: String,
    pub root_format: Format,
    pub subvolumes: Vec<Subvolume>,
    pub mounts: Vec<MountSpec>,
    pub swapfile: Option<SwapFile>,
    pub erased: Vec<String>,
    pub kept: Vec<String>,
    pub warnings: Vec<String>,
}

impl Plan {
    /// Canonical serialization: serde_json of the plan. Field order is the
    /// declaration order, every collection is a `Vec` built in a fixed order,
    /// and no maps are serialized, so the bytes are deterministic.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a plan always serializes")
    }

    /// Lower-case hex SHA-256 of [`Plan::canonical_bytes`].
    pub fn digest(&self) -> String {
        let hash = Sha256::digest(self.canonical_bytes());
        hash.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn volume(&self, role: Role) -> Option<&Volume> {
        self.volumes.iter().find(|v| v.role == role)
    }

    /// Human summary of the consequences: what is erased, created, changed and kept.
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
                human_bytes(s.old_sectors * self.log_sec(&s.disk)),
                human_bytes(s.new_bytes),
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
                human_bytes(p.sectors * self.log_sec(&p.disk)),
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
                "Encrypt the root partition with LUKS2 (UUID {}) using your passphrase; open it as /dev/mapper/{}.",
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
                human_bytes(f.bytes),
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
        for k in &self.kept {
            v.push(format!("Kept unchanged: {k}"));
        }
        for w in &self.warnings {
            v.push(format!("Warning: {w}"));
        }
        v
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

/// Where Rot's root goes before the common part of planning.
struct Layout {
    disks: Vec<DiskIdentity>,
    table: Option<TableChange>,
    shrink: Option<ShrinkOp>,
    new_partitions: Vec<NewPartition>,
    /// ESP, boot and BIOS boot volumes.
    volumes: Vec<Volume>,
    root_partuuid: String,
    root_bytes: u64,
    root_created: bool,
    erased: Vec<String>,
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

fn find_partition<'a>(
    snap: &'a Snapshot,
    partuuid: &str,
) -> Result<(&'a Disk, &'a BlockDev), Refusal> {
    snap.storage
        .by_partuuid(partuuid)
        .ok_or_else(|| Refusal::PartitionNotFound {
            partuuid: partuuid.into(),
        })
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

fn existing_volume(role: Role, p: &BlockDev, format: Option<Format>) -> Volume {
    let partuuid = p.partuuid.clone().unwrap_or_default();
    Volume {
        role,
        device: by_partuuid(&partuuid),
        partuuid,
        fstype: format
            .as_ref()
            .map(|f| f.fstype.clone())
            .or_else(|| p.fstype.clone()),
        format,
        created: false,
        bytes: p.size,
    }
}

fn created_volume(np: &NewPartition, ls: u64, format: Option<Format>) -> Volume {
    Volume {
        role: np.role,
        partuuid: np.partuuid.clone(),
        device: by_partuuid(&np.partuuid),
        fstype: format.as_ref().map(|f| f.fstype.clone()),
        format,
        created: true,
        bytes: np.sectors * ls,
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
            human_bytes(bytes),
            human_bytes(RECOMMENDED_ROOT)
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
        volumes.push(created_volume(&bb, ls, None));
        volumes.push(created_volume(
            &boot,
            ls,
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
            Some(vfat(&ids.esp_volid, ESP_LABEL)),
        ));
        parts.push(esp);
    }
    let root_end = align_down(last_usable + 1, align).saturating_sub(1);
    if root_end <= next || (root_end + 1 - next) * ls < MIN_ROOT {
        return Err(Refusal::TooSmall {
            what: format!("{path} ({})", human_bytes(disk.dev.size)),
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
        }),
        shrink: None,
        new_partitions: parts,
        volumes,
        root_partuuid: ids.root_partuuid.clone(),
        root_bytes,
        root_created: true,
        erased,
        kept: Vec::new(),
        warnings,
    })
}

fn plan_alongside(
    req: &Request,
    snap: &Snapshot,
    disk_id: &str,
    target: &crate::request::AlongsideTarget,
) -> Result<Layout, Refusal> {
    if snap.platform == Platform::AppleSilicon {
        return Err(Refusal::Platform(
            "On Apple Silicon, install into the space prepared by the Asahi installer.".into(),
        ));
    }
    let disk = find_disk(snap, disk_id)?;
    let sp = alongside::space_for(snap, disk, &req.esp, target)?;
    let size = req.size.unwrap_or(sp.default);
    let lay = sp.layout(size).ok_or_else(|| {
        Refusal::InvalidRequest(format!(
            "Rot's size must be a multiple of 1 MiB between {} and {} here.",
            human_bytes(alongside::MIN_TOTAL),
            human_bytes(sp.max)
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
    let shrink = match (&sp.shrink, lay.shrink_end) {
        (Some(sh), Some(new_end)) => Some(ShrinkOp {
            disk: disk.dev.path.clone(),
            path: sh.path.clone(),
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
        existing_volume(Role::Esp, esp, None),
        created_volume(&boot, ls, Some(vfat(&ids.boot_volid, BOOT_LABEL))),
    ];
    Ok(Layout {
        disks: vec![DiskIdentity::of(disk, snap)],
        table: Some(TableChange {
            disk: disk.dev.path.clone(),
            new_label: None,
        }),
        shrink,
        new_partitions: vec![boot, root],
        volumes,
        root_partuuid: ids.root_partuuid.clone(),
        root_bytes,
        root_created: true,
        erased: Vec::new(),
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
    if format_esp {
        warnings.push(format!(
            "{} will be formatted; boot files of every other system on it are erased.",
            esp.path
        ));
        erased.push(esp.describe());
    } else if esp.size < 512 * MIB {
        warnings.push(format!(
            "{} is {}; kernels and initramfs images are stored on it, 512 MiB or more is recommended.",
            esp.path,
            human_bytes(esp.size)
        ));
    }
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
        volumes: vec![existing_volume(Role::Esp, esp, esp_format)],
        root_partuuid: root.partuuid.clone().unwrap_or_default(),
        root_bytes: root.size,
        root_created: false,
        erased,
        kept,
        warnings,
    })
}

/// Free regions after the macOS container and before the final
/// RecoveryOSContainer, aligned to 1 MiB.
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

fn plan_apple(
    req: &Request,
    snap: &Snapshot,
    region_start: Option<u64>,
) -> Result<Layout, Refusal> {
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
    match &req.esp {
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
    let ls = disk.log_sec();
    let avail = align_down(region.sectors() * ls, MIB);
    let size = req.size.unwrap_or(avail);
    if !size.is_multiple_of(MIB) || size > avail {
        return Err(Refusal::InvalidRequest(format!(
            "Rot's size must be a multiple of 1 MiB and at most {}.",
            human_bytes(avail)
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
    Ok(Layout {
        disks: vec![DiskIdentity::of(disk, snap)],
        table: Some(TableChange {
            disk: disk.dev.path.clone(),
            new_label: None,
        }),
        shrink: None,
        new_partitions: vec![root],
        volumes: vec![existing_volume(Role::Esp, esp, None)],
        root_partuuid: req.ids.root_partuuid.clone(),
        root_bytes,
        root_created: true,
        erased: Vec::new(),
        kept: disk.parts.iter().map(BlockDev::describe).collect(),
        warnings: root_size_warning(root_bytes).into_iter().collect(),
    })
}

fn validate_target(target: &str) -> Result<(), Refusal> {
    let bad = !target.starts_with('/')
        || target == "/"
        || target.ends_with('/')
        || target.split('/').any(|c| c == "." || c == "..")
        || target
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == ',');
    if bad {
        return Err(Refusal::InvalidRequest(format!(
            "The target {target:?} must be an absolute directory other than / (for example /mnt)."
        )));
    }
    Ok(())
}

fn subvolumes(swapfile: bool) -> Vec<Subvolume> {
    let mut v: Vec<Subvolume> = [
        ("@", "/"),
        ("@home", "/home"),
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

/// Every new partition must lie inside the disk's usable area, be aligned, and
/// overlap neither another new partition nor any kept existing partition.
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
            if w[1].0 <= w[0].1 {
                return Err(Refusal::Internal(format!(
                    "{} would overlap {}",
                    w[1].2, w[0].2
                )));
            }
        }
    }
    Ok(())
}

/// Plan the storage changes for a request. Pure: no I/O, no randomness.
pub fn plan(req: &Request, snap: &Snapshot) -> Result<Plan, Refusal> {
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
    let mut lay = match &req.mode {
        Mode::Erase { disk } => plan_erase(req, snap, disk)?,
        Mode::Alongside { disk, target } => plan_alongside(req, snap, disk, target)?,
        Mode::Manual { root } => plan_manual(req, snap, root)?,
        Mode::AppleFree { region_start } => plan_apple(req, snap, *region_start)?,
    };
    verify_geometry(snap, &lay)?;

    let ids = &req.ids;
    let fs = req.filesystem;
    let swapfile = match req.swap {
        Swap::File { bytes } => {
            if bytes == 0 || !bytes.is_multiple_of(MIB) || bytes > lay.root_bytes / 2 {
                return Err(Refusal::InvalidRequest(format!(
                    "The swap file must be a multiple of 1 MiB and at most half the root partition ({}).",
                    human_bytes(lay.root_bytes / 2)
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
    let root_part_device = by_partuuid(&lay.root_partuuid);
    let luks = req.encrypt.then(|| LuksSpec {
        partuuid: lay.root_partuuid.clone(),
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
    lay.volumes.push(Volume {
        role: Role::Root,
        partuuid: lay.root_partuuid.clone(),
        device: root_part_device,
        fstype: Some(if req.encrypt {
            "crypto_LUKS".into()
        } else {
            fs.id().into()
        }),
        // The partition itself is formatted as LUKS or directly with the file system.
        format: None,
        created: lay.root_created,
        bytes: lay.root_bytes,
    });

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
    let has_boot = lay.volumes.iter().any(|v| v.role == Role::Boot);
    for v in &lay.volumes {
        let (mp, options) = match v.role {
            Role::BiosBoot | Role::Root => continue,
            Role::Boot => ("/boot", v.fstype.as_deref() == Some("vfat")),
            Role::Esp if has_boot => ("/efi", true),
            Role::Esp => ("/boot", true),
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
    // Parents before children; stable within a depth.
    mounts.sort_by_key(|m| m.target.matches('/').count());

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
        luks,
        root_device,
        root_format,
        subvolumes,
        mounts,
        swapfile,
        erased: lay.erased,
        kept: lay.kept,
        warnings: lay.warnings,
    })
}
