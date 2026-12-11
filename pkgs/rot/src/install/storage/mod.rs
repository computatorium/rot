use std::collections::BTreeSet;

use anyhow::{Context, Result, bail};

use crate::common::process::Elevation;
use crate::common::units::{GIB, MIB, exact_bytes, human_bytes};
use crate::install::alongside::{self, MIN_TOTAL};
use crate::install::ids;
use crate::install::input::{SecretInput, TextInput};
use crate::install::origin::Suggested;
use crate::install::probe::inspect::{EspInfo, Loader, ShrinkFs};
use crate::install::probe::storage::{
    self as lsb, APPLE_APFS, APPLE_ISC, APPLE_RECOVERY, BlockDev, Disk, FreeRegion, Storage,
};
use crate::install::probe::{Platform, Probe, RunMode};
use crate::install::state::InstallState;

mod commands;

pub use commands::*;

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
/// Where a shared EFI system partition is mounted when Rot boots from its own XBOOTLDR partition.
pub const MNT_EFI: &str = "/mnt/efi";
pub const XBOOT_LABEL: &str = "ROTBOOT";
/// What an installation next to another system changed, kept on ROTBOOT for the uninstaller.
pub const ALONGSIDE_RECORD: &str = "/mnt/boot/rot/alongside.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Alongside,
    Erase,
    Prepared,
    AppleFree,
    Recovery,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Alongside => "Install next to the existing systems",
            Mode::Erase => "Erase a disk and install",
            Mode::Prepared => "Use prepared partitions",
            Mode::AppleFree => "Install into the space prepared by the Asahi installer",
            Mode::Recovery => "Recover or redeploy an existing installation",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Mode::Alongside => {
                "Creates a 1 GiB boot partition and a root partition in free space, or in space taken from the end of an unmounted NTFS or ext4 partition, which is shrunk first without changing its files. The EFI system partition is shared and never formatted. Rot becomes the first boot entry and its menu offers the other systems."
            }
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

    pub fn available(probe: &Probe) -> Vec<Mode> {
        match (probe.platform, probe.run_mode) {
            (_, RunMode::FirstBoot) => Vec::new(),
            (_, RunMode::InPlace) => vec![Mode::Alongside],
            (Some(Platform::AppleSilicon), _) => vec![Mode::AppleFree, Mode::Recovery],
            _ => vec![Mode::Alongside, Mode::Erase, Mode::Prepared, Mode::Recovery],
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
    /// Alongside: the chosen space's id and Rot's size in GiB.
    pub space: Option<String>,
    pub size: TextInput,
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
            space: s.space.value.clone(),
            size: TextInput::new(s.size.value.clone()),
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
    pub space: Suggested<Option<String>>,
    pub size: Suggested<String>,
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
    let modes = Mode::available(probe);
    let spaces = alongside::spaces(probe);
    let suggested = alongside::suggest(&spaces.spaces);
    let others = suggested
        .as_ref()
        .map(|(sp, _)| alongside::other_systems(probe, &sp.esp))
        .unwrap_or_default();
    let has_other_os = !others.is_empty()
        || probe.storage.disks.iter().flat_map(|d| &d.parts).any(|p| {
            matches!(
                p.fstype.as_deref(),
                Some("ntfs" | "ext4" | "btrfs" | "xfs" | "crypto_LUKS")
            ) && !p.is_esp_type()
        });

    let mode = match &recovery {
        Some((root, _)) if modes.contains(&Mode::Recovery) => Suggested::detected(
            Mode::Recovery,
            format!("an interrupted installation already formatted {root}"),
        ),
        _ if modes.len() == 1 => {
            Suggested::detected(modes[0], "the only way to install from a running system")
        }
        _ if modes.contains(&Mode::Alongside) && suggested.is_some() && has_other_os => {
            Suggested::detected(
                Mode::Alongside,
                if others.is_empty() {
                    "this computer already has data on its disks; nothing is erased".to_string()
                } else {
                    format!(
                        "{} is installed; it stays and appears in the boot menu",
                        others.join(" and ")
                    )
                },
            )
        }
        _ => {
            let first = modes
                .iter()
                .copied()
                .find(|m| *m != Mode::Alongside)
                .unwrap_or(Mode::Recovery);
            Suggested::default(first, "the usual way to install on this computer")
        }
    };
    let (space, size) = match suggested {
        Some((sp, why)) => (
            Suggested::detected(Some(sp.id.clone()), why),
            if sp.shrinks() {
                Suggested::default(alongside::gib_text(sp.default), sp.reason.clone())
            } else {
                Suggested::detected(alongside::gib_text(sp.default), sp.reason.clone())
            },
        ),
        None => (
            Suggested::default(None, "no free space or shrinkable partition was found"),
            Suggested::default(String::new(), "choose a space first"),
        ),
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
        space,
        size,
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

/// The extended boot loader partition Rot boots from when it shares another system's ESP.
#[derive(Clone, Debug)]
pub struct Xboot {
    pub device: String,
    pub partuuid: String,
    pub fs_uuid: String,
    pub volid: String,
}

/// A partition shrunk from its end; its start, type, PARTUUID, name and attributes stay.
#[derive(Clone, Debug)]
pub struct Resize {
    pub part: String,
    pub partn: u32,
    pub fs: ShrinkFs,
    pub start: u64,
    pub end: u64,
    pub new_end: u64,
    pub new_size: u64,
    /// Bytes before shrinking.
    pub size: u64,
    pub parttype: String,
    pub partuuid: String,
    pub name: Option<String>,
    pub flags: Option<String>,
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
    pub xboot_partuuid: String,
    pub xboot_fat: (String, String),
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
            xboot_partuuid: ids::uuid_v4()?,
            xboot_fat: ids::fat_volume_id()?,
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
            xboot_partuuid: p(),
            xboot_fat: (p(), p()),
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
    pub resize: Option<Resize>,
    pub xboot: Option<Xboot>,
    /// Boot menu entries for other Linux systems on the shared ESP.
    pub chainload: Vec<Loader>,
    /// Systems that stay bootable, for messages.
    pub others: Vec<String>,
    /// The disk's partitions before and after, one line each.
    pub before: Vec<String>,
    pub after: Vec<String>,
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

    pub fn xboot_config_device(&self) -> Option<String> {
        self.xboot
            .as_ref()
            .map(|x| format!("/dev/disk/by-uuid/{}", x.fs_uuid))
    }

    /// Mount points under the target: (device, target, options), in mount order.
    pub fn mounts(&self) -> Vec<(String, &'static str, &'static str)> {
        let mut v = vec![(self.root_fs_device(), MNT, "")];
        match &self.xboot {
            Some(x) => {
                v.push((x.device.clone(), MNT_BOOT, "umask=0077"));
                v.push((self.esp.device.clone(), MNT_EFI, "umask=0077"));
            }
            None => v.push((self.esp.device.clone(), MNT_BOOT, "umask=0077")),
        }
        v
    }

    /// Device names an existing host flake may use for "/" and "/boot".
    pub fn accepted_devices(&self) -> (Vec<String>, Vec<String>) {
        let mut root = vec![self.root_config_device(), self.root_fs_device()];
        if self.root.luks.is_none() {
            root.push(format!("/dev/disk/by-partuuid/{}", self.root.partuuid));
            root.push(format!("/dev/disk/by-label/{ROOT_LABEL}"));
        }
        let boot = match &self.xboot {
            Some(x) => vec![
                format!("/dev/disk/by-uuid/{}", x.fs_uuid),
                by_partuuid(&x.partuuid),
                format!("/dev/disk/by-label/{XBOOT_LABEL}"),
            ],
            None => vec![
                self.esp_config_device(),
                by_partuuid(&self.esp.partuuid),
                self.esp.device.clone(),
            ],
        };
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

fn free_partition_numbers(disk: &Disk, n: usize) -> Result<Vec<u32>> {
    let used: BTreeSet<u32> = disk.parts.iter().filter_map(|p| p.partn).collect();
    if used.len() != disk.parts.len() {
        bail!("partition numbers of {} are not known", disk.dev.path);
    }
    let free: Vec<u32> = (1..=128).filter(|x| !used.contains(x)).take(n).collect();
    if free.len() < n {
        bail!("{} has no free partition table entries left", disk.dev.path);
    }
    Ok(free)
}

fn layout_line(number: u32, start: u64, end: u64, ls: u64, what: &str) -> (u64, String) {
    (
        start,
        format!(
            "{number:>3}  {:>10}  {what}",
            human_bytes((end + 1 - start) * ls)
        ),
    )
}

fn part_what(p: &BlockDev) -> String {
    let mut v = Vec::new();
    if let Some(t) = p.parttypename.as_ref() {
        v.push(t.clone());
    }
    if let Some(f) = &p.fstype {
        v.push(f.clone());
    }
    if let Some(l) = p.label.as_ref().or(p.partlabel.as_ref()) {
        v.push(format!("\"{l}\""));
    }
    v.join(", ")
}

fn plan_alongside(choices: &StorageChoices, probe: &Probe, ids: &Ids) -> Result<Plan> {
    if probe.is_apple() {
        bail!("On Apple Silicon, install into the space prepared by the Asahi installer.");
    }
    let storage = &probe.storage;
    let spaces = alongside::spaces(probe);
    let id = choices
        .space
        .as_deref()
        .context("Choose where Rot goes: free space or a partition to shrink.")?;
    let sp = spaces.spaces.iter().find(|s| s.id == id).context(
        "The chosen space is no longer available; read the disks again (r) and choose again.",
    )?;
    let size = alongside::size_for(sp, choices.size.trimmed())
        .context("Enter Rot's size in GiB, for example 60.")?;
    if size < MIN_TOTAL || size > sp.max {
        bail!(
            "Rot's size must be between {} and {} here.",
            human_bytes(MIN_TOTAL),
            human_bytes(sp.max)
        );
    }
    let lay = sp
        .layout(size)
        .context("This size does not fit the chosen space.")?;
    let disk = storage
        .disk(&sp.disk)
        .with_context(|| format!("{} is no longer present; refresh (r).", sp.disk))?;
    let (_, esp) = storage
        .partition(&sp.esp)
        .with_context(|| format!("{} is no longer present; refresh (r).", sp.esp))?;
    let info: &EspInfo = match probe.inspect.esps.get(&sp.esp) {
        Some(Ok(i)) => i,
        _ => bail!(
            "The EFI system partition {} could not be inspected.",
            sp.esp
        ),
    };
    let ls = sp.log_sec;
    let nums = free_partition_numbers(disk, 2)?;
    let (type_code, type_name) = part_type_code(probe);
    let new_parts = vec![
        NewPart {
            number: nums[0],
            start: lay.xboot.0,
            end: lay.xboot.1,
            type_code: "EA00",
            type_name: "Linux extended boot (XBOOTLDR)",
            name: "rot-boot",
            partuuid: ids.xboot_partuuid.clone(),
        },
        NewPart {
            number: nums[1],
            start: lay.root.0,
            end: lay.root.1,
            type_code,
            type_name,
            name: ROOT_LABEL,
            partuuid: ids.root_partuuid.clone(),
        },
    ];
    let resize = match (&sp.shrink, lay.shrink_end) {
        (Some(sh), Some(new_end)) => {
            if sh.name.as_deref().is_some_and(|n| n.contains(':')) {
                bail!(
                    "{} has a partition name containing ':', which the partitioning tool cannot keep. Rename the partition or use free space.",
                    sh.part
                );
            }
            Some(Resize {
                part: sh.part.clone(),
                partn: sh.partn,
                fs: sh.fs,
                start: sh.start,
                end: sh.end,
                new_end,
                new_size: (new_end + 1 - sh.start) * ls,
                size: sh.size,
                parttype: sh.parttype.clone(),
                partuuid: sh.partuuid.clone(),
                name: sh.name.clone(),
                flags: sh.flags.clone(),
            })
        }
        _ => None,
    };
    let root_bytes = (lay.root.1 + 1 - lay.root.0) * ls;
    let mut warnings = Vec::new();
    if root_bytes < RECOMMENDED_ROOT {
        warnings.push(format!(
            "The root partition will be {}; {} or more is recommended for desktops and updates.",
            human_bytes(root_bytes),
            human_bytes(RECOMMENDED_ROOT)
        ));
    }
    if let Some(r) = &resize {
        warnings.push(format!(
            "Shrinking a file system is safe when it is healthy, but a power cut while {} is resized can damage it. Back up what matters first.",
            r.part
        ));
    }
    if info.systemd_boot {
        warnings.push("The EFI system partition already has systemd-boot; Rot's copy and its loader.conf replace it, and the other system's entries stay in the menu.".to_string());
    }
    let chainload = info.loaders.clone();
    let mut others: Vec<String> = Vec::new();
    if info.windows {
        others.push("Windows".to_string());
    }
    others.extend(chainload.iter().map(|l| l.title.clone()));

    let free_line = |r: &FreeRegion| {
        (
            r.start,
            format!("     {:>10}  free space", human_bytes(r.sectors() * ls)),
        )
    };
    let mut before: Vec<(u64, String)> = Vec::new();
    let mut after: Vec<(u64, String)> = Vec::new();
    let mut after_ranges: Vec<(u64, u64)> = Vec::new();
    for p in &disk.parts {
        let Some((st, en)) = p.sector_range(ls) else {
            continue;
        };
        let n = p.partn.unwrap_or(0);
        before.push(layout_line(n, st, en, ls, &part_what(p)));
        let (en2, what) = match &resize {
            Some(r) if r.part == p.path => (
                r.new_end,
                format!("{} (shrunk from {})", part_what(p), human_bytes(p.size)),
            ),
            _ => (en, part_what(p)),
        };
        after.push(layout_line(n, st, en2, ls, &what));
        after_ranges.push((st, en2));
    }
    for np in &new_parts {
        after.push(layout_line(
            np.number,
            np.start,
            np.end,
            ls,
            &format!("new: {} (Rot)", np.type_name),
        ));
        after_ranges.push((np.start, np.end));
    }
    let (first, last) = lsb::usable_range(disk).context("the disk is too small for a GPT")?;
    let big = |r: &FreeRegion| r.sectors() * ls >= MIB;
    before.extend(
        lsb::free_regions(disk)
            .iter()
            .filter(|r| big(r))
            .map(free_line),
    );
    after.extend(
        lsb::free_between(first, last, after_ranges)
            .iter()
            .filter(|r| big(r))
            .map(free_line),
    );
    before.sort();
    after.sort();

    let kept = disk
        .parts
        .iter()
        .filter(|p| resize.as_ref().is_none_or(|r| r.part != p.path))
        .map(|p| describe_part(p, ls))
        .collect();
    Ok(Plan {
        mode: Mode::Alongside,
        disks: vec![DiskIdentity::of(disk)],
        new_table: None,
        part_disk: Some(disk.dev.path.clone()),
        new_parts,
        esp: Esp {
            device: esp.path.clone(),
            partuuid: esp.partuuid.clone().unwrap_or_default(),
            fs_uuid: esp
                .uuid
                .clone()
                .with_context(|| format!("{} has no file system UUID", esp.path))?,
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
            size: root_bytes,
        },
        kept,
        warnings,
        confirm: None,
        apple: false,
        resize,
        xboot: Some(Xboot {
            device: by_partuuid(&ids.xboot_partuuid),
            partuuid: ids.xboot_partuuid.clone(),
            fs_uuid: ids.xboot_fat.1.clone(),
            volid: ids.xboot_fat.0.clone(),
        }),
        chainload,
        others,
        before: before.into_iter().map(|(_, l)| l).collect(),
        after: after.into_iter().map(|(_, l)| l).collect(),
    })
}

/// Pure: reads only the probe data.
pub fn plan(choices: &StorageChoices, probe: &Probe, ids: &Ids) -> Result<Plan> {
    let storage = &probe.storage;
    let mut warnings = Vec::new();
    match choices.mode {
        Mode::Alongside => plan_alongside(choices, probe, ids),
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
                resize: None,
                xboot: None,
                chainload: Vec::new(),
                others: Vec::new(),
                before: Vec::new(),
                after: Vec::new(),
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
                resize: None,
                xboot: None,
                chainload: Vec::new(),
                others: Vec::new(),
                before: Vec::new(),
                after: Vec::new(),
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
                resize: None,
                xboot: None,
                chainload: Vec::new(),
                others: Vec::new(),
                before: Vec::new(),
                after: Vec::new(),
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
                resize: None,
                xboot: None,
                chainload: Vec::new(),
                others: Vec::new(),
                before: Vec::new(),
                after: Vec::new(),
            })
        }
    }
}
