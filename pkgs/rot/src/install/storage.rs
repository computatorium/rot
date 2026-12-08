use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};

use crate::common::cancel::CancelToken;
use crate::common::process::{Cmd, Elevation};
use crate::install::ids;
use crate::install::input::SecretInput;
use crate::install::origin::Suggested;
use crate::install::probe::storage::{
    self as lsb, APPLE_APFS, APPLE_ISC, APPLE_RECOVERY, BlockDev, Disk, FreeRegion, Storage,
};
use crate::install::probe::{Platform, Probe};
use crate::install::state::InstallState;
use crate::install::units::{GIB, MIB, exact_bytes, human_bytes};

pub const SUDO: Elevation = Elevation::Sudo { interactive: false };
pub const MIN_ROOT: u64 = 16 * GIB;
pub const RECOMMENDED_ROOT: u64 = 40 * GIB;
pub const ESP_SIZE: u64 = GIB;
pub const MIN_ESP: u64 = 256 * MIB;
pub const MAPPER: &str = "cryptroot";
pub const ROOT_LABEL: &str = "rot";
pub const ESP_LABEL: &str = "ESP";
pub const MNT: &str = "/mnt";
pub const MNT_BOOT: &str = "/mnt/boot";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Erase,
    Prepared,
    AppleFree,
    Recovery,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Erase => "Erase a disk and install",
            Mode::Prepared => "Use prepared partitions",
            Mode::AppleFree => "Install into the space prepared by the Asahi installer",
            Mode::Recovery => "Recover or redeploy an existing installation",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Mode::Erase => {
                "Creates a new GPT partition table on the chosen disk with a 1 GiB EFI system partition and a root partition using the rest. Everything on that disk is erased."
            }
            Mode::Prepared => {
                "Uses an EFI system partition and a root partition that you created beforehand (for example with the shell, F2). The root partition is formatted; the EFI system partition is kept unless you choose to format it. Nothing else changes."
            }
            Mode::AppleFree => {
                "Creates one root partition inside the free space the Asahi installer left between macOS and the recovery container, and reuses the EFI system partition created for this installation. macOS, its recovery, the macOS stub and all other partitions are never touched."
            }
            Mode::Recovery => {
                "Mounts an existing root file system (unlocking it if encrypted) and its EFI system partition, then writes or keeps the configuration and runs the installation again. Nothing is formatted."
            }
        }
    }

    pub fn available(platform: Option<Platform>) -> Vec<Mode> {
        match platform {
            Some(Platform::AppleSilicon) => vec![Mode::AppleFree, Mode::Recovery],
            _ => vec![Mode::Erase, Mode::Prepared, Mode::Recovery],
        }
    }
}

#[derive(Clone, Debug)]
pub struct StorageChoices {
    pub mode: Mode,
    pub disk: Option<String>,
    pub esp: Option<String>,
    pub root: Option<String>,
    pub format_esp: bool,
    pub region: Option<u64>,
    pub encrypt: bool,
    pub passphrase: SecretInput,
    pub confirm: SecretInput,
}

impl StorageChoices {
    pub fn new(s: &Suggestion) -> StorageChoices {
        StorageChoices {
            mode: s.mode.value,
            disk: s.disk.value.clone(),
            esp: s.esp.value.clone(),
            root: s.root.value.clone(),
            format_esp: false,
            region: None,
            encrypt: s.encrypt.value,
            passphrase: SecretInput::default(),
            confirm: SecretInput::default(),
        }
    }

    pub fn needs_new_passphrase(&self) -> bool {
        self.encrypt && self.mode != Mode::Recovery
    }

    pub fn passphrase_error(&self, existing_luks: bool) -> Option<String> {
        if self.mode == Mode::Recovery {
            if existing_luks && self.passphrase.is_empty() {
                return Some("Enter the passphrase of the encrypted root partition.".into());
            }
            return None;
        }
        if !self.encrypt {
            return None;
        }
        if self.passphrase.is_empty() {
            return Some("Enter an encryption passphrase.".into());
        }
        if self.passphrase.secret != self.confirm.secret {
            return Some(if self.confirm.is_empty() {
                "Enter the passphrase a second time to confirm it.".into()
            } else {
                "The two passphrases do not match.".into()
            });
        }
        None
    }

    pub fn passphrase_warning(&self) -> Option<String> {
        if !self.needs_new_passphrase() || self.passphrase.is_empty() {
            return None;
        }
        if !self.passphrase.secret.expose().is_ascii() {
            return Some("The passphrase contains non-ASCII characters. They must be typed with the console keyboard layout at boot; ASCII is safer.".into());
        }
        (self.passphrase.len() < 12).then(|| {
            "Short passphrases are weak protection for an encrypted disk; 12 or more characters are recommended.".into()
        })
    }
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub mode: Suggested<Mode>,
    pub disk: Suggested<Option<String>>,
    pub esp: Suggested<Option<String>>,
    pub root: Suggested<Option<String>>,
    pub encrypt: Suggested<bool>,
}

fn canonical(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_else(|_| p.to_string())
}

pub fn suggest(probe: &Probe, laptop: bool, prior: Option<&InstallState>) -> Suggestion {
    let apple = probe.is_apple();
    let recovery = prior
        .filter(|st| st.formatted)
        .map(|st| (canonical(&st.root_device), canonical(&st.esp_device)))
        .filter(|(root, _)| probe.storage.partition(root).is_some());
    let modes = Mode::available(probe.platform);

    let mode = match &recovery {
        Some((root, _)) => Suggested::detected(
            Mode::Recovery,
            format!("an interrupted installation already formatted {root}"),
        ),
        None => Suggested::default(modes[0], "the usual way to install on this computer"),
    };

    let internal: Vec<&Disk> = erase_candidates(probe)
        .into_iter()
        .filter(|d| d.busy.is_empty() && !d.dev.removable && d.dev.tran.as_deref() != Some("usb"))
        .filter(|d| d.dev.size >= MIN_ROOT + ESP_SIZE)
        .collect();
    let disk = match internal.as_slice() {
        _ if apple => Suggested::default(None, "Macs install next to macOS"),
        [d] => Suggested::detected(
            Some(d.dev.path.clone()),
            format!("the only internal disk: {}", d.identity_line()),
        ),
        [] => Suggested::default(None, "no internal disk is large enough"),
        _ => Suggested::default(None, "there are several disks; choose one"),
    };

    let esps = esp_candidates(probe);
    let esp = match (&recovery, esps.as_slice()) {
        (Some((_, esp)), _) if !apple => {
            Suggested::detected(Some(esp.clone()), "used by the interrupted installation")
        }
        (_, [(_, p)]) => Suggested::detected(Some(p.path.clone()), "the only EFI system partition"),
        _ => Suggested::default(None, "choose the EFI system partition"),
    };

    let root = match &recovery {
        Some((root, _)) => {
            Suggested::detected(Some(root.clone()), "used by the interrupted installation")
        }
        None => Suggested::default(None, "choose the root partition"),
    };

    let encrypt = if laptop && !apple {
        Suggested::detected(
            true,
            "a laptop: encryption protects your data if it is lost or stolen",
        )
    } else {
        Suggested::default(false, "off unless you choose it")
    };

    Suggestion {
        mode,
        disk,
        esp,
        root,
        encrypt,
    }
}

/// Identity of a disk that will be written, rechecked immediately before the first write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskIdentity {
    pub path: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub wwn: Option<String>,
    pub tran: Option<String>,
    pub size: u64,
    pub log_sec: u64,
    pub ptuuid: Option<String>,
    /// Existing partitions: (path, PARTUUID, start in 512-byte units, size).
    pub parts: Vec<(String, Option<String>, Option<u64>, u64)>,
}

impl DiskIdentity {
    pub fn of(disk: &Disk) -> DiskIdentity {
        let d = &disk.dev;
        DiskIdentity {
            path: d.path.clone(),
            model: d.model.clone(),
            serial: d.serial.clone(),
            wwn: d.wwn.clone(),
            tran: d.tran.clone(),
            size: d.size,
            log_sec: disk.log_sec(),
            ptuuid: d.ptuuid.clone(),
            parts: disk
                .parts
                .iter()
                .map(|p| (p.path.clone(), p.partuuid.clone(), p.start512, p.size))
                .collect(),
        }
    }

    pub fn lines(&self) -> Vec<String> {
        let unknown = || "not reported".to_string();
        vec![
            format!("Device: {}", self.path),
            format!("Model: {}", self.model.clone().unwrap_or_else(unknown)),
            format!("Serial: {}", self.serial.clone().unwrap_or_else(unknown)),
            format!("WWN: {}", self.wwn.clone().unwrap_or_else(unknown)),
            format!("Connection: {}", self.tran.clone().unwrap_or_else(unknown)),
            format!("Size: {}", exact_bytes(self.size)),
            format!("Logical sector size: {} bytes", self.log_sec),
            format!(
                "Partition table ID: {}",
                self.ptuuid.clone().unwrap_or_else(|| "none".into())
            ),
        ]
    }

    /// Compare with the disk as it is now; any difference aborts.
    pub fn verify(&self, now: &Disk) -> Result<()> {
        let fresh = DiskIdentity::of(now);
        let mut diffs = Vec::new();
        if fresh.serial != self.serial {
            diffs.push(format!("serial {:?} -> {:?}", self.serial, fresh.serial));
        }
        if fresh.wwn != self.wwn {
            diffs.push(format!("WWN {:?} -> {:?}", self.wwn, fresh.wwn));
        }
        if fresh.size != self.size {
            diffs.push(format!("size {} -> {}", self.size, fresh.size));
        }
        if fresh.log_sec != self.log_sec {
            diffs.push(format!("sector size {} -> {}", self.log_sec, fresh.log_sec));
        }
        if fresh.ptuuid != self.ptuuid {
            diffs.push(format!(
                "partition table ID {:?} -> {:?}",
                self.ptuuid, fresh.ptuuid
            ));
        }
        if fresh.parts != self.parts {
            diffs.push("the partition layout differs from the reviewed one".to_string());
        }
        if !diffs.is_empty() {
            bail!(
                "{} changed since the plan was reviewed ({}). Nothing was written. Refresh the hardware information (r) and review the plan again.",
                self.path,
                diffs.join("; ")
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct NewPart {
    pub number: u32,
    pub start: u64,
    pub end: u64,
    pub type_code: &'static str,
    pub type_name: &'static str,
    pub name: &'static str,
    pub partuuid: String,
}

#[derive(Clone, Debug)]
pub struct Esp {
    pub device: String,
    pub partuuid: String,
    pub fs_uuid: String,
    pub format_volid: Option<String>,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Luks {
    pub uuid: String,
    pub format: bool,
}

#[derive(Clone, Debug)]
pub struct Root {
    pub device: String,
    pub partuuid: String,
    pub luks: Option<Luks>,
    pub format: bool,
    /// ext4 UUID; unknown for an existing encrypted root until it is opened.
    pub fs_uuid: Option<String>,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Ids {
    pub disk_guid: String,
    pub esp_partuuid: String,
    pub root_partuuid: String,
    pub luks_uuid: String,
    pub ext4_uuid: String,
    pub fat: (String, String),
}

impl Ids {
    pub fn generate() -> Result<Ids> {
        Ok(Ids {
            disk_guid: ids::uuid_v4()?,
            esp_partuuid: ids::uuid_v4()?,
            root_partuuid: ids::uuid_v4()?,
            luks_uuid: ids::uuid_v4()?,
            ext4_uuid: ids::uuid_v4()?,
            fat: ids::fat_volume_id()?,
        })
    }

    pub fn preview() -> Ids {
        let p = || "(chosen at review)".to_string();
        Ids {
            disk_guid: p(),
            esp_partuuid: p(),
            root_partuuid: p(),
            luks_uuid: p(),
            ext4_uuid: p(),
            fat: (p(), p()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub mode: Mode,
    pub disks: Vec<DiskIdentity>,
    pub new_table: Option<(String, String)>,
    pub part_disk: Option<String>,
    pub new_parts: Vec<NewPart>,
    pub esp: Esp,
    pub root: Root,
    pub kept: Vec<String>,
    pub warnings: Vec<String>,
    /// Text the user types to confirm destructive steps; `None` when nothing is formatted.
    pub confirm: Option<String>,
    pub apple: bool,
}

impl Plan {
    pub fn destructive(&self) -> bool {
        self.new_table.is_some()
            || !self.new_parts.is_empty()
            || self.root.format
            || self.esp.format_volid.is_some()
    }

    pub fn root_fs_device(&self) -> String {
        if self.root.luks.is_some() {
            format!("/dev/mapper/{MAPPER}")
        } else {
            self.root.device.clone()
        }
    }

    pub fn root_config_device(&self) -> String {
        match &self.root.fs_uuid {
            Some(u) => format!("/dev/disk/by-uuid/{u}"),
            None => format!("/dev/mapper/{MAPPER}"),
        }
    }

    pub fn luks_config_device(&self) -> Option<String> {
        self.root
            .luks
            .as_ref()
            .map(|l| format!("/dev/disk/by-uuid/{}", l.uuid))
    }

    pub fn esp_config_device(&self) -> String {
        format!("/dev/disk/by-uuid/{}", self.esp.fs_uuid)
    }

    /// Device names an existing host flake may use for "/" and "/boot".
    pub fn accepted_devices(&self) -> (Vec<String>, Vec<String>) {
        let mut root = vec![self.root_config_device(), self.root_fs_device()];
        if self.root.luks.is_none() {
            root.push(format!("/dev/disk/by-partuuid/{}", self.root.partuuid));
            root.push(format!("/dev/disk/by-label/{ROOT_LABEL}"));
        }
        let boot = vec![
            self.esp_config_device(),
            format!("/dev/disk/by-partuuid/{}", self.esp.partuuid),
            self.esp.device.clone(),
        ];
        (root, boot)
    }
}

fn by_partuuid(u: &str) -> String {
    format!("/dev/disk/by-partuuid/{u}")
}

fn part_type_code(probe: &Probe) -> (&'static str, &'static str) {
    if probe.is_apple() {
        ("8305", "Linux root (ARM64)")
    } else {
        ("8304", "Linux root (x86-64)")
    }
}

pub fn partition_busy(storage: &Storage, part: &BlockDev) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![part.kname.clone()];
    let mut seen = BTreeSet::new();
    for m in &part.mountpoints {
        out.push(format!("{} is mounted at {m}", part.path));
    }
    while let Some(k) = stack.pop() {
        if !seen.insert(k.clone()) {
            continue;
        }
        for d in storage
            .all
            .iter()
            .filter(|d| d.pkname.as_deref() == Some(k.as_str()))
        {
            out.push(format!(
                "{} ({}) is active on top of {}",
                d.path, d.kind, part.path
            ));
            for m in &d.mountpoints {
                out.push(format!("{} is mounted at {m}", d.path));
            }
            stack.push(d.kname.clone());
        }
    }
    out
}

fn describe_part(p: &BlockDev, log_sec: u64) -> String {
    let range = p
        .sector_range(log_sec)
        .map(|(s, e)| format!("sectors {s}-{e}"))
        .unwrap_or_else(|| "range unknown".into());
    let mut s = format!("{} ({range}, {}", p.path, human_bytes(p.size));
    if let Some(t) = p.parttypename.as_ref().or(p.parttype.as_ref()) {
        s.push_str(&format!(", {t}"));
    }
    if let Some(l) = &p.partlabel {
        s.push_str(&format!(", \"{l}\""));
    }
    if let Some(f) = &p.fstype {
        s.push_str(&format!(", {f}"));
    }
    s.push(')');
    s
}

/// Busy disks are listed here and refused at planning time.
pub fn erase_candidates(probe: &Probe) -> Vec<&Disk> {
    probe
        .storage
        .disks
        .iter()
        .filter(|d| !d.dev.read_only && d.dev.kind == "disk")
        .collect()
}

pub fn esp_candidates(probe: &Probe) -> Vec<(&Disk, &BlockDev)> {
    probe
        .storage
        .disks
        .iter()
        .flat_map(|d| d.parts.iter().map(move |p| (d, p)))
        .filter(|(_, p)| p.is_esp_type())
        .collect()
}

pub fn root_candidates(probe: &Probe, recovery: bool) -> Vec<(&Disk, &BlockDev)> {
    probe
        .storage
        .disks
        .iter()
        .flat_map(|d| d.parts.iter().map(move |p| (d, p)))
        .filter(|(_, p)| {
            !p.is_esp_type()
                && !p.parttype_is(APPLE_APFS)
                && !p.parttype_is(APPLE_ISC)
                && !p.parttype_is(APPLE_RECOVERY)
                && !p.read_only
        })
        .filter(|(_, p)| {
            !recovery || matches!(p.fstype.as_deref(), Some("ext4") | Some("crypto_LUKS"))
        })
        .collect()
}

pub fn apple_disk(probe: &Probe) -> Option<(&Disk, &BlockDev)> {
    let u = probe.asahi_esp.as_deref()?;
    probe.storage.by_partuuid(u)
}

/// Free regions after the macOS containers and before the final RecoveryOSContainer.
pub fn apple_regions(disk: &Disk) -> Result<Vec<FreeRegion>> {
    let ls = disk.log_sec();
    let mut parts: Vec<(&BlockDev, (u64, u64))> = disk
        .parts
        .iter()
        .filter_map(|p| p.sector_range(ls).map(|r| (p, r)))
        .collect();
    if parts.len() != disk.parts.len() {
        bail!(
            "the partition layout of {} could not be read completely",
            disk.dev.path
        );
    }
    parts.sort_by_key(|(_, r)| r.0);
    let Some((first, _)) = parts.first() else {
        bail!(
            "{} has no partitions; this is not a prepared Apple disk",
            disk.dev.path
        );
    };
    if !first.parttype_is(APPLE_ISC) {
        bail!(
            "the first partition of {} is not the iBootSystemContainer; refusing to plan on an unexpected layout",
            disk.dev.path
        );
    }
    let Some((last, (recovery_start, _))) = parts.last() else {
        bail!("{} has no partitions", disk.dev.path);
    };
    if !last.parttype_is(APPLE_RECOVERY) {
        bail!(
            "the last partition of {} is not the RecoveryOSContainer; refusing to plan on an unexpected layout",
            disk.dev.path
        );
    }
    let macos_end = parts
        .iter()
        .filter(|(p, _)| p.parttype_is(APPLE_APFS))
        .map(|(_, (_, e))| *e)
        .min()
        .ok_or_else(|| anyhow::anyhow!("no macOS APFS container found on {}", disk.dev.path))?;
    let align = (MIB / ls).max(1);
    Ok(lsb::gaps_between(disk)
        .into_iter()
        .filter(|g| g.start > macos_end && g.end < *recovery_start)
        .filter_map(|g| {
            let start = g.start.div_ceil(align) * align;
            (start <= g.end).then_some(FreeRegion { start, end: g.end })
        })
        .collect())
}

fn next_partition_number(disk: &Disk) -> Result<u32> {
    let used: BTreeSet<u32> = disk.parts.iter().filter_map(|p| p.partn).collect();
    if used.len() != disk.parts.len() {
        bail!("partition numbers of {} are not known", disk.dev.path);
    }
    (1..=128)
        .find(|n| !used.contains(n))
        .ok_or_else(|| anyhow::anyhow!("{} has no free partition table entry", disk.dev.path))
}

/// Pure: reads only the probe data.
pub fn plan(choices: &StorageChoices, probe: &Probe, ids: &Ids) -> Result<Plan> {
    let storage = &probe.storage;
    let mut warnings = Vec::new();
    match choices.mode {
        Mode::Erase => {
            if probe.is_apple() {
                bail!(
                    "Apple Silicon internal storage has no whole-disk erase path. Use the space prepared by the Asahi installer."
                );
            }
            let path = choices
                .disk
                .as_deref()
                .context("Choose the disk to erase.")?;
            let disk = storage.disk(path).with_context(|| {
                format!("{path} is no longer present; refresh (r) and choose again.")
            })?;
            if !disk.busy.is_empty() {
                bail!(
                    "{path} is in use and cannot be erased: {}. If this is the installer's own medium, choose another disk.",
                    disk.busy.join("; ")
                );
            }
            if disk.dev.read_only {
                bail!("{path} is read-only.");
            }
            let ls = disk.log_sec();
            let total = disk.total_sectors();
            let entry_sectors = (128u64 * 128).div_ceil(ls);
            let last_usable = total
                .checked_sub(2 + entry_sectors)
                .context("the disk is too small for a GPT")?;
            let align = (MIB / ls).max(1);
            let esp_start = align;
            let esp_end = esp_start + ESP_SIZE / ls - 1;
            let root_start = esp_end + 1;
            let root_end = ((last_usable + 1) / align) * align - 1;
            if root_end <= root_start || (root_end + 1 - root_start) * ls < MIN_ROOT {
                bail!(
                    "{path} ({}) is too small: Rot needs at least {} for the root file system plus 1 GiB for the EFI system partition.",
                    human_bytes(disk.dev.size),
                    human_bytes(MIN_ROOT)
                );
            }
            let root_bytes = (root_end + 1 - root_start) * ls;
            if root_bytes < RECOMMENDED_ROOT {
                warnings.push(format!(
                    "The root partition will be {}; {} or more is recommended for desktops and updates.",
                    human_bytes(root_bytes),
                    human_bytes(RECOMMENDED_ROOT)
                ));
            }
            if disk.dev.removable || disk.dev.hotplug {
                warnings.push(format!("{path} is a removable or hot-pluggable disk."));
            }
            let (type_code, type_name) = part_type_code(probe);
            let new_parts = vec![
                NewPart {
                    number: 1,
                    start: esp_start,
                    end: esp_end,
                    type_code: "EF00",
                    type_name: "EFI system partition",
                    name: "ESP",
                    partuuid: ids.esp_partuuid.clone(),
                },
                NewPart {
                    number: 2,
                    start: root_start,
                    end: root_end,
                    type_code,
                    type_name,
                    name: ROOT_LABEL,
                    partuuid: ids.root_partuuid.clone(),
                },
            ];
            let kept = Vec::new();
            Ok(Plan {
                mode: Mode::Erase,
                disks: vec![DiskIdentity::of(disk)],
                new_table: Some((disk.dev.path.clone(), ids.disk_guid.clone())),
                part_disk: Some(disk.dev.path.clone()),
                esp: Esp {
                    device: by_partuuid(&ids.esp_partuuid),
                    partuuid: ids.esp_partuuid.clone(),
                    fs_uuid: ids.fat.1.clone(),
                    format_volid: Some(ids.fat.0.clone()),
                    size: ESP_SIZE,
                },
                root: Root {
                    device: by_partuuid(&ids.root_partuuid),
                    partuuid: ids.root_partuuid.clone(),
                    luks: choices.encrypt.then(|| Luks {
                        uuid: ids.luks_uuid.clone(),
                        format: true,
                    }),
                    format: true,
                    fs_uuid: Some(ids.ext4_uuid.clone()),
                    size: root_bytes,
                },
                kept,
                new_parts,
                warnings,
                confirm: Some(disk.dev.path.clone()),
                apple: false,
            })
        }
        Mode::Prepared => {
            if probe.is_apple() {
                bail!("On Apple Silicon, install into the space prepared by the Asahi installer.");
            }
            let esp_path = choices
                .esp
                .as_deref()
                .context("Choose the EFI system partition.")?;
            let root_path = choices
                .root
                .as_deref()
                .context("Choose the root partition.")?;
            if esp_path == root_path {
                bail!("The EFI system partition and the root partition must be different.");
            }
            let (esp_disk, esp) = storage
                .partition(esp_path)
                .with_context(|| format!("{esp_path} is no longer present; refresh (r)."))?;
            let (root_disk, root) = storage
                .partition(root_path)
                .with_context(|| format!("{root_path} is no longer present; refresh (r)."))?;
            if !esp.is_esp_type() {
                bail!("{esp_path} is not marked as an EFI system partition (GPT type EF00).");
            }
            if !choices.format_esp && esp.fstype.as_deref() != Some("vfat") {
                bail!(
                    "{esp_path} has no FAT file system; choose to format it or prepare it first."
                );
            }
            if esp.size < MIN_ESP {
                bail!(
                    "{esp_path} is {}; the EFI system partition needs at least {}.",
                    human_bytes(esp.size),
                    human_bytes(MIN_ESP)
                );
            }
            if root.size < MIN_ROOT {
                bail!(
                    "{root_path} is {}; Rot needs at least {} for the root file system.",
                    human_bytes(root.size),
                    human_bytes(MIN_ROOT)
                );
            }
            for p in [esp, root] {
                let busy = partition_busy(storage, p);
                if !busy.is_empty() {
                    bail!("{} is in use: {}", p.path, busy.join("; "));
                }
            }
            let esp_uuid = if choices.format_esp {
                ids.fat.1.clone()
            } else {
                esp.uuid
                    .clone()
                    .with_context(|| format!("{esp_path} has no file system UUID"))?
            };
            let esp_partuuid = esp
                .partuuid
                .clone()
                .with_context(|| format!("{esp_path} has no PARTUUID"))?;
            let root_partuuid = root
                .partuuid
                .clone()
                .with_context(|| format!("{root_path} has no PARTUUID"))?;
            if root.size < RECOMMENDED_ROOT {
                warnings.push(format!(
                    "{root_path} is {}; {} or more is recommended.",
                    human_bytes(root.size),
                    human_bytes(RECOMMENDED_ROOT)
                ));
            }
            if let Some(fs) = &root.fstype {
                warnings.push(format!(
                    "{root_path} currently contains a {fs} file system; it will be erased."
                ));
            }
            let mut disks = vec![DiskIdentity::of(root_disk)];
            if esp_disk.dev.path != root_disk.dev.path {
                disks.push(DiskIdentity::of(esp_disk));
            }
            let kept = [esp_disk, root_disk]
                .iter()
                .flat_map(|d| d.parts.iter().map(move |p| (*d, p)))
                .filter(|(_, p)| p.path != root.path && !(choices.format_esp && p.path == esp.path))
                .map(|(d, p)| describe_part(p, d.log_sec()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            Ok(Plan {
                mode: Mode::Prepared,
                disks,
                new_table: None,
                part_disk: None,
                new_parts: Vec::new(),
                esp: Esp {
                    device: esp.path.clone(),
                    partuuid: esp_partuuid,
                    fs_uuid: esp_uuid,
                    format_volid: choices.format_esp.then(|| ids.fat.0.clone()),
                    size: esp.size,
                },
                root: Root {
                    device: root.path.clone(),
                    partuuid: root_partuuid,
                    luks: choices.encrypt.then(|| Luks {
                        uuid: ids.luks_uuid.clone(),
                        format: true,
                    }),
                    format: true,
                    fs_uuid: Some(ids.ext4_uuid.clone()),
                    size: root.size,
                },
                kept,
                warnings,
                confirm: Some(root.path.clone()),
                apple: false,
            })
        }
        Mode::AppleFree => {
            if !probe.is_apple() {
                bail!("This mode is only for Apple Silicon Macs.");
            }
            let (disk, esp) = apple_disk(probe).context(
                "The EFI system partition named by the Asahi boot chain was not found. Run the Asahi Linux installer from macOS first.",
            )?;
            if esp.fstype.as_deref() != Some("vfat") {
                bail!(
                    "The Asahi EFI system partition {} has no FAT file system; rerun the Asahi installer.",
                    esp.path
                );
            }
            let busy = partition_busy(storage, esp);
            if !busy.is_empty() {
                bail!("{} is in use: {}", esp.path, busy.join("; "));
            }
            let regions = apple_regions(disk)?;
            if regions.is_empty() {
                bail!(
                    "No free space was found between macOS and the recovery container on {}. In the Asahi installer, choose to leave free space for another OS (for example by resizing macOS), then boot this installer again.",
                    disk.dev.path
                );
            }
            let ls = disk.log_sec();
            let region = match choices.region {
                Some(start) => regions
                    .iter()
                    .find(|r| r.start == start)
                    .copied()
                    .context("The chosen free space region no longer exists; choose again.")?,
                None => *regions
                    .iter()
                    .max_by_key(|r| r.sectors())
                    .expect("non-empty"),
            };
            let bytes = region.sectors() * ls;
            if bytes < MIN_ROOT {
                bail!(
                    "The free space ({}) is smaller than the {} Rot needs. Free more space with the Asahi installer.",
                    human_bytes(bytes),
                    human_bytes(MIN_ROOT)
                );
            }
            if bytes < RECOMMENDED_ROOT {
                warnings.push(format!(
                    "The root partition will be {}; {} or more is recommended.",
                    human_bytes(bytes),
                    human_bytes(RECOMMENDED_ROOT)
                ));
            }
            let number = next_partition_number(disk)?;
            let (type_code, type_name) = part_type_code(probe);
            let esp_uuid = esp
                .uuid
                .clone()
                .with_context(|| format!("{} has no file system UUID", esp.path))?;
            let kept = disk.parts.iter().map(|p| describe_part(p, ls)).collect();
            Ok(Plan {
                mode: Mode::AppleFree,
                disks: vec![DiskIdentity::of(disk)],
                new_table: None,
                part_disk: Some(disk.dev.path.clone()),
                new_parts: vec![NewPart {
                    number,
                    start: region.start,
                    end: region.end,
                    type_code,
                    type_name,
                    name: ROOT_LABEL,
                    partuuid: ids.root_partuuid.clone(),
                }],
                esp: Esp {
                    device: esp.path.clone(),
                    partuuid: esp.partuuid.clone().unwrap_or_default(),
                    fs_uuid: esp_uuid,
                    format_volid: None,
                    size: esp.size,
                },
                root: Root {
                    device: by_partuuid(&ids.root_partuuid),
                    partuuid: ids.root_partuuid.clone(),
                    luks: choices.encrypt.then(|| Luks {
                        uuid: ids.luks_uuid.clone(),
                        format: true,
                    }),
                    format: true,
                    fs_uuid: Some(ids.ext4_uuid.clone()),
                    size: bytes,
                },
                kept,
                warnings,
                confirm: Some("CREATE".to_string()),
                apple: true,
            })
        }
        Mode::Recovery => {
            let root_path = choices
                .root
                .as_deref()
                .context("Choose the existing root partition.")?;
            let esp_path = match (probe.is_apple(), choices.esp.as_deref()) {
                (true, _) => apple_disk(probe)
                    .map(|(_, p)| p.path.as_str())
                    .context("The Asahi EFI system partition was not found.")?,
                (false, Some(p)) => p,
                (false, None) => bail!("Choose the EFI system partition."),
            };
            let (root_disk, root) = storage
                .partition(root_path)
                .with_context(|| format!("{root_path} is no longer present; refresh (r)."))?;
            let (esp_disk, esp) = storage
                .partition(esp_path)
                .with_context(|| format!("{esp_path} is no longer present; refresh (r)."))?;
            if esp.fstype.as_deref() != Some("vfat") {
                bail!("{esp_path} has no FAT file system.");
            }
            let encrypted = match root.fstype.as_deref() {
                Some("ext4") => false,
                Some("crypto_LUKS") => true,
                other => bail!(
                    "{root_path} contains {}; recovery expects an ext4 or LUKS-encrypted root.",
                    other.unwrap_or("no recognized file system")
                ),
            };
            for p in [esp, root] {
                let busy = partition_busy(storage, p);
                if !busy.is_empty() {
                    bail!(
                        "{} is in use: {}. If it is mounted from an earlier attempt, it will be reused only after you unmount it (umount -R /mnt in the shell).",
                        p.path,
                        busy.join("; ")
                    );
                }
            }
            let uuid = root
                .uuid
                .clone()
                .with_context(|| format!("{root_path} has no UUID"))?;
            let mut disks = vec![DiskIdentity::of(root_disk)];
            if esp_disk.dev.path != root_disk.dev.path {
                disks.push(DiskIdentity::of(esp_disk));
            }
            Ok(Plan {
                mode: Mode::Recovery,
                disks,
                new_table: None,
                part_disk: None,
                new_parts: Vec::new(),
                esp: Esp {
                    device: esp.path.clone(),
                    partuuid: esp.partuuid.clone().unwrap_or_default(),
                    fs_uuid: esp
                        .uuid
                        .clone()
                        .with_context(|| format!("{esp_path} has no file system UUID"))?,
                    format_volid: None,
                    size: esp.size,
                },
                root: Root {
                    device: root.path.clone(),
                    partuuid: root.partuuid.clone().unwrap_or_default(),
                    luks: encrypted.then(|| Luks {
                        uuid: uuid.clone(),
                        format: false,
                    }),
                    format: false,
                    fs_uuid: (!encrypted).then_some(uuid),
                    size: root.size,
                },
                kept: Vec::new(),
                warnings,
                confirm: None,
                apple: probe.is_apple(),
            })
        }
    }
}

pub fn operations(plan: &Plan) -> Vec<String> {
    let mut ops = Vec::new();
    if let Some((disk, guid)) = &plan.new_table {
        ops.push(format!(
            "Erase every partition and all data on {disk} and create a new GPT partition table (disk GUID {guid})."
        ));
    }
    for p in &plan.new_parts {
        let ls = plan.disks[0].log_sec;
        ops.push(format!(
            "Create partition {} on {}: sectors {}-{} ({}), type {} ({}), name \"{}\", PARTUUID {}.",
            p.number,
            plan.part_disk.as_deref().unwrap_or("?"),
            p.start,
            p.end,
            exact_bytes((p.end + 1 - p.start) * ls),
            p.type_code,
            p.type_name,
            p.name,
            p.partuuid
        ));
    }
    match &plan.esp.format_volid {
        Some(_) => ops.push(format!(
            "Format the EFI system partition {} as FAT32, label {ESP_LABEL}, UUID {}.",
            plan.esp.device, plan.esp.fs_uuid
        )),
        None => ops.push(format!(
            "Keep the EFI system partition {} (UUID {}) without formatting; only boot files are added or updated.",
            plan.esp.device, plan.esp.fs_uuid
        )),
    }
    if let Some(l) = &plan.root.luks {
        if l.format {
            ops.push(format!(
                "Encrypt {} with LUKS2 (UUID {}) using your passphrase, and open it as /dev/mapper/{MAPPER}.",
                plan.root.device, l.uuid
            ));
        } else {
            ops.push(format!(
                "Unlock the existing LUKS volume {} (UUID {}) as /dev/mapper/{MAPPER}.",
                plan.root.device, l.uuid
            ));
        }
    }
    if plan.root.format {
        ops.push(format!(
            "Format {} as ext4, label {ROOT_LABEL}, UUID {}.",
            plan.root_fs_device(),
            plan.root.fs_uuid.as_deref().unwrap_or("?")
        ));
    } else {
        ops.push(format!(
            "Keep the existing root file system on {} without formatting.",
            plan.root_fs_device()
        ));
    }
    ops.push(format!(
        "Mount {} at {MNT} and {} at {MNT_BOOT}.",
        plan.root_fs_device(),
        plan.esp.device
    ));
    if plan.apple {
        ops.push("Keep the m1n1 boot payload that started this installer as m1n1/boot.bin.known-good on the EFI system partition, if no known-good copy exists yet.".to_string());
    }
    ops
}

pub fn partition_cmds(plan: &Plan) -> Result<Vec<Cmd>> {
    let mut cmds = Vec::new();
    if let Some((disk, guid)) = &plan.new_table {
        cmds.push(
            Cmd::tool("sgdisk")?
                .arg("--zap-all")
                .arg(disk)
                .elevate(SUDO),
        );
        let mut c = Cmd::tool("sgdisk")?
            .arg("--set-alignment=1")
            .arg("--clear")
            .arg(format!("--disk-guid={guid}"));
        for p in &plan.new_parts {
            c = new_part_args(c, p);
        }
        cmds.push(c.arg(disk).elevate(SUDO));
    } else if let Some(disk) = &plan.part_disk {
        let mut c = Cmd::tool("sgdisk")?.arg("--set-alignment=1");
        for p in &plan.new_parts {
            c = new_part_args(c, p);
        }
        cmds.push(c.arg(disk).elevate(SUDO));
    }
    Ok(cmds)
}

fn new_part_args(c: Cmd, p: &NewPart) -> Cmd {
    c.arg(format!("--new={}:{}:{}", p.number, p.start, p.end))
        .arg(format!("--typecode={}:{}", p.number, p.type_code))
        .arg(format!("--change-name={}:{}", p.number, p.name))
        .arg(format!("--partition-guid={}:{}", p.number, p.partuuid))
}

pub fn wipe_cmd(device: &str) -> Result<Cmd> {
    Ok(Cmd::tool("wipefs")?.arg("--all").arg(device).elevate(SUDO))
}

pub fn mkfs_esp_cmd(device: &str, volid: &str) -> Result<Cmd> {
    Ok(Cmd::tool("mkfs.vfat")?
        .args(["-F", "32", "-n", ESP_LABEL, "-i", volid])
        .arg(device)
        .elevate(SUDO))
}

/// The passphrase is attached by the caller with `stdin_secret`.
pub fn luks_format_cmd(device: &str, uuid: &str) -> Result<Cmd> {
    Ok(Cmd::tool("cryptsetup")?
        .args([
            "luksFormat",
            "--batch-mode",
            "--type",
            "luks2",
            "--uuid",
            uuid,
            "--key-file=-",
        ])
        .arg(device)
        .elevate(SUDO))
}

/// The passphrase is attached by the caller with `stdin_secret`.
pub fn luks_open_cmd(device: &str) -> Result<Cmd> {
    Ok(Cmd::tool("cryptsetup")?
        .args(["open", "--type", "luks", "--key-file=-"])
        .arg(device)
        .arg(MAPPER)
        .elevate(SUDO))
}

pub fn luks_close_cmd() -> Result<Cmd> {
    Ok(Cmd::tool("cryptsetup")?
        .args(["close", MAPPER])
        .elevate(SUDO))
}

pub fn mkfs_root_cmd(device: &str, uuid: &str) -> Result<Cmd> {
    Ok(Cmd::tool("mkfs.ext4")?
        .args(["-F", "-U", uuid, "-L", ROOT_LABEL])
        .arg(device)
        .elevate(SUDO))
}

pub fn mount_cmds(plan: &Plan) -> Result<Vec<Cmd>> {
    Ok(vec![
        Cmd::tool("mount")?
            .arg(plan.root_fs_device())
            .arg(MNT)
            .elevate(SUDO),
        Cmd::tool("install")?
            .args(["-d", "-m", "0755", MNT_BOOT])
            .elevate(SUDO),
        Cmd::tool("mount")?
            .args(["-o", "umask=0077"])
            .arg(&plan.esp.device)
            .arg(MNT_BOOT)
            .elevate(SUDO),
    ])
}

pub fn review_commands(plan: &Plan) -> Result<Vec<String>> {
    let mut v: Vec<String> = partition_cmds(plan)?.iter().map(Cmd::display).collect();
    if let Some(volid) = &plan.esp.format_volid {
        v.push(wipe_cmd(&plan.esp.device)?.display());
        v.push(mkfs_esp_cmd(&plan.esp.device, volid)?.display());
    }
    if let Some(l) = &plan.root.luks {
        if l.format {
            v.push(wipe_cmd(&plan.root.device)?.display());
            v.push(format!(
                "{}   (passphrase on standard input)",
                luks_format_cmd(&plan.root.device, &l.uuid)?.display()
            ));
        }
        v.push(format!(
            "{}   (passphrase on standard input)",
            luks_open_cmd(&plan.root.device)?.display()
        ));
    } else if plan.root.format {
        v.push(wipe_cmd(&plan.root.device)?.display());
    }
    if plan.root.format
        && let Some(u) = &plan.root.fs_uuid
    {
        v.push(mkfs_root_cmd(&plan.root_fs_device(), u)?.display());
    }
    v.extend(mount_cmds(plan)?.iter().map(Cmd::display));
    Ok(v)
}

/// Re-read the disks and compare with the reviewed plan, immediately before the first write.
pub fn recheck(plan: &Plan, cancel: &CancelToken) -> Result<()> {
    let storage = lsb::assemble(lsb::lsblk(None, cancel)?);
    for id in &plan.disks {
        let disk = storage
            .disk(&id.path)
            .with_context(|| format!("{} is no longer present. Nothing was written.", id.path))?;
        id.verify(disk)?;
        if plan.new_table.as_ref().is_some_and(|(d, _)| d == &id.path) && !disk.busy.is_empty() {
            bail!(
                "{} is now in use ({}). Nothing was written.",
                id.path,
                disk.busy.join("; ")
            );
        }
    }
    for path in [&plan.root.device, &plan.esp.device] {
        if let Some((_, p)) = storage.partition(path) {
            let busy = partition_busy(&storage, p);
            if !busy.is_empty() {
                bail!(
                    "{path} is now in use ({}). Nothing was written.",
                    busy.join("; ")
                );
            }
        }
    }
    Ok(())
}
