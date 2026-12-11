//! Privileged, read-only inspection of what installing next to another system may use:
//! how far NTFS and ext4 file systems can shrink, and what is on the EFI system partitions.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::common::cancel::CancelToken;
use crate::common::fsutil::fs_space;
use crate::common::process::{Cmd, Elevation, Finished};
use crate::install::log::{WORK_DIR, private_dir};
use crate::install::probe::storage::{BlockDev, Disk, GPT_ESP, Storage};

const SUDO: Elevation = Elevation::Sudo { interactive: false };
/// A failing disk can stall the read-only file system queries for minutes.
const QUERY_TIMEOUT: u32 = 120;

pub const XBOOTLDR: &str = "bc13c2ff-59e6-4262-a352-b275fd6f7172";
pub const WINDOWS_RECOVERY: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
pub const MS_RESERVED: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShrinkFs {
    Ntfs,
    Ext4,
}

impl ShrinkFs {
    pub fn of(fstype: Option<&str>) -> Option<ShrinkFs> {
        match fstype? {
            "ntfs" => Some(ShrinkFs::Ntfs),
            "ext4" => Some(ShrinkFs::Ext4),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            ShrinkFs::Ntfs => "ntfs",
            ShrinkFs::Ext4 => "ext4",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ShrinkFs::Ntfs => "NTFS",
            ShrinkFs::Ext4 => "ext4",
        }
    }
}

/// The smallest size a file system can be shrunk to, or why it cannot be shrunk.
pub type FsMin = Result<u64, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loader {
    /// Directory under EFI/, as stored on the partition.
    pub dir: String,
    /// Path of the boot program relative to the partition root, e.g. /EFI/ubuntu/shimx64.efi.
    pub efi: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EspInfo {
    pub free: u64,
    pub windows: bool,
    pub systemd_boot: bool,
    pub nixos: bool,
    pub loaders: Vec<Loader>,
    /// Where it is mounted in this mount namespace (installing in place).
    pub mountpoint: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Inspection {
    /// Partitions some running system holds open (mounted, swap, device mapper), found even
    /// when its mounts are not visible here.
    pub held: BTreeSet<String>,
    pub fs: BTreeMap<String, FsMin>,
    pub esps: BTreeMap<String, Result<EspInfo, String>>,
}

/// Why a disk cannot hold Rot next to what is on it; `Ok` is its EFI system partition.
pub fn disk_esp(disk: &Disk) -> Result<&BlockDev, String> {
    let d = &disk.dev;
    if d.removable || d.hotplug || d.tran.as_deref() == Some("usb") {
        return Err("a removable disk".into());
    }
    if d.read_only {
        return Err("read-only".into());
    }
    if d.pttype.as_deref() != Some("gpt") {
        return Err(match d.pttype.as_deref() {
            Some(t) => format!("a {} partition table; Rot needs GPT", t.to_uppercase()),
            None => "no partition table".into(),
        });
    }
    if disk.parts.iter().any(|p| p.parttype_is(XBOOTLDR)) {
        return Err("another system already uses its extended boot partition".into());
    }
    disk.parts
        .iter()
        .find(|p| p.parttype_is(GPT_ESP))
        .ok_or_else(|| "no EFI system partition".into())
}

/// Partitions never offered for shrinking and never mentioned.
pub fn system_partition(p: &BlockDev) -> bool {
    [GPT_ESP, XBOOTLDR, WINDOWS_RECOVERY, MS_RESERVED]
        .iter()
        .any(|t| p.parttype_is(t))
        || matches!(p.fstype.as_deref(), None | Some("swap"))
}

/// Whether the kernel refuses exclusive access to a block device because something holds it.
/// Needs root; reports `false` otherwise.
pub fn held(dev: &str) -> bool {
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EXCL | libc::O_CLOEXEC)
        .open(dev)
        .is_err_and(|e| e.raw_os_error() == Some(libc::EBUSY))
}

/// Why a partition cannot be shrunk before inspecting its file system; `None` when it may be.
pub fn shrink_refusal(storage: &Storage, held: &BTreeSet<String>, p: &BlockDev) -> Option<String> {
    let busy = crate::install::storage::partition_busy(storage, p);
    if !busy.is_empty() {
        return Some(format!("in use ({})", busy.join("; ")));
    }
    if held.contains(&p.path) {
        return Some("in use by the running system".into());
    }
    match p.fstype.as_deref() {
        Some("ntfs") | Some("ext4") => None,
        Some("BitLocker") => Some("encrypted with BitLocker".into()),
        Some("crypto_LUKS") => Some("encrypted (LUKS)".into()),
        Some("LVM2_member") => Some("an LVM volume".into()),
        Some("zfs_member") => Some("part of a ZFS pool".into()),
        Some(fs) => Some(format!("{fs} cannot be shrunk safely by the installer")),
        None => Some("no recognized file system".into()),
    }
}

pub fn run(storage: &Storage, cancel: &CancelToken) -> Inspection {
    let mut out = Inspection::default();
    if crate::common::tools::is_root() {
        out.held = storage
            .disks
            .iter()
            .flat_map(|d| &d.parts)
            .filter(|p| held(&p.path))
            .map(|p| p.path.clone())
            .collect();
    }
    for disk in &storage.disks {
        let Ok(esp) = disk_esp(disk) else {
            continue;
        };
        out.esps.insert(
            esp.path.clone(),
            esp_info(esp, cancel).map_err(|e| format!("{e:#}")),
        );
        for p in disk.parts.iter().filter(|p| !system_partition(p)) {
            if shrink_refusal(storage, &out.held, p).is_some() {
                continue;
            }
            if let Some(fs) = ShrinkFs::of(p.fstype.as_deref()) {
                out.fs.insert(p.path.clone(), fs_min(fs, &p.path, cancel));
            }
        }
    }
    out
}

fn first_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no message")
        .to_string()
}

fn fs_min(fs: ShrinkFs, dev: &str, cancel: &CancelToken) -> FsMin {
    let r = match fs {
        ShrinkFs::Ntfs => ntfs_min(dev, cancel),
        ShrinkFs::Ext4 => ext4_min(dev, cancel),
    };
    r.unwrap_or_else(|e| Err(format!("could not be inspected: {e:#}")))
}

/// Exit codes of `ntfs-3g.probe` (NTFS_VOLUME_* in ntfs-3g's volume.h).
pub fn ntfs_probe_refusal(code: Option<i32>) -> Option<String> {
    Some(
        match code? {
            0 => return None,
            12 => "not a valid NTFS file system",
            13 => "the NTFS file system is inconsistent; run chkdsk in Windows",
            14 => {
                "Windows is hibernated or uses Fast Startup; start Windows and shut it down fully (hold Shift while choosing Shut down), or turn off Fast Startup"
            }
            15 => {
                "Windows was not shut down cleanly; start Windows and shut it down fully (hold Shift while choosing Shut down)"
            }
            16 => "the file system is in use",
            17 => "it is part of a RAID set",
            19 => "it could not be read with the installer's privileges",
            _ => "the NTFS file system cannot be opened safely",
        }
        .to_string(),
    )
}

/// "You might resize at N bytes ..." from `ntfsresize --info`.
pub fn parse_ntfsresize_info(out: &str) -> Option<u64> {
    out.lines().find_map(|l| {
        l.trim()
            .strip_prefix("You might resize at ")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

/// Run a privileged read-only query; `Ok(Err(reason))` when it hung.
fn query(tool: &str, args: &[&str], cancel: &CancelToken) -> Result<Result<Finished, String>> {
    let out = Cmd::tool(tool)?
        .args(args)
        .elevate(SUDO)
        .timeout(QUERY_TIMEOUT)?
        .capture(cancel)?;
    if out.timed_out() {
        return Ok(Err(format!(
            "{tool} did not finish within {} minutes; the disk may be failing",
            QUERY_TIMEOUT / 60
        )));
    }
    Ok(Ok(out))
}

fn ntfs_min(dev: &str, cancel: &CancelToken) -> Result<FsMin> {
    let probe = match query("ntfs-3g.probe", &["--readwrite", dev], cancel)? {
        Ok(f) => f,
        Err(why) => return Ok(Err(why)),
    };
    if let Some(why) = ntfs_probe_refusal(probe.status.code()) {
        return Ok(Err(why));
    }
    let info = match query("ntfsresize", &["--info", "--no-progress-bar", dev], cancel)? {
        Ok(f) => f,
        Err(why) => return Ok(Err(why)),
    };
    let text = format!("{}\n{}", info.stdout_str(), info.stderr_str());
    if text.contains("scheduled for check") {
        return Ok(Err(
            "Windows marked the file system for a check; run chkdsk /f in Windows".into(),
        ));
    }
    if !info.success() {
        return Ok(Err(format!("ntfsresize refused it: {}", first_line(&text))));
    }
    Ok(parse_ntfsresize_info(&text)
        .ok_or_else(|| "ntfsresize reported no minimum size".to_string()))
}

/// ("Estimated minimum size of the filesystem: N" in blocks, "Block size: B") -> bytes.
pub fn parse_ext4_min(resize2fs_p: &str, dumpe2fs_h: &str) -> Option<u64> {
    let blocks: u64 = resize2fs_p.lines().find_map(|l| {
        l.trim()
            .strip_prefix("Estimated minimum size of the filesystem:")?
            .trim()
            .parse()
            .ok()
    })?;
    let block: u64 = dumpe2fs_h
        .lines()
        .find_map(|l| l.strip_prefix("Block size:")?.trim().parse().ok())?;
    blocks.checked_mul(block)
}

fn ext4_min(dev: &str, cancel: &CancelToken) -> Result<FsMin> {
    let p = match query("resize2fs", &["-P", dev], cancel)? {
        Ok(f) => f,
        Err(why) => return Ok(Err(why)),
    };
    if !p.success() {
        let text = format!("{}\n{}", p.stderr_str(), p.stdout_str());
        return Ok(Err(if text.contains("e2fsck") {
            "the file system needs a check (it was not unmounted cleanly or has errors); start the system that uses it and shut it down normally".into()
        } else {
            format!("resize2fs refused it: {}", first_line(&text))
        }));
    }
    let h = match query("dumpe2fs", &["-h", dev], cancel)? {
        Ok(f) => f,
        Err(why) => return Ok(Err(why)),
    };
    if !h.success() {
        return Ok(Err(format!(
            "dumpe2fs could not read it: {}",
            first_line(&h.stderr_str())
        )));
    }
    Ok(parse_ext4_min(&p.stdout_str(), &h.stdout_str())
        .ok_or_else(|| "its minimum size could not be determined".to_string()))
}

fn esp_info(esp: &BlockDev, cancel: &CancelToken) -> Result<EspInfo> {
    if let Some(m) = esp.mountpoints.first() {
        let mut info = read_esp(Path::new(m))?;
        info.mountpoint = Some(m.clone());
        return Ok(info);
    }
    private_dir(Path::new(WORK_DIR))?;
    let dir = PathBuf::from(WORK_DIR).join("esp-inspect");
    if !dir.exists() {
        fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // SAFETY: getuid and getgid cannot fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let mount = |ro: &str| -> Result<()> {
        Cmd::tool("mount")?
            .args(["-t", "vfat", "-o"])
            .arg(format!(
                "{ro}nodev,nosuid,noexec,uid={uid},gid={gid},umask=0077"
            ))
            .arg(&esp.path)
            .arg(&dir)
            .elevate(SUDO)
            .run_checked(cancel, "mounting the EFI system partition")?;
        Ok(())
    };
    // A file system the running system has mounted read-write (outside this mount namespace's
    // view) can only be mounted again read-write; it is only read here.
    if let Err(e) = mount("ro,") {
        if !held(&esp.path) {
            return Err(e);
        }
        mount("")?;
    }
    let info = read_esp(&dir);
    let umount = Cmd::tool("umount")?
        .arg(&dir)
        .elevate(SUDO)
        .run_checked(cancel, "unmounting the EFI system partition");
    let info = info?;
    umount?;
    Ok(info)
}

fn entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Case-insensitive child lookup, as FAT names are.
fn child(dir: &Path, name: &str) -> Option<String> {
    entries(dir)
        .into_iter()
        .find(|e| e.eq_ignore_ascii_case(name))
}

fn has(root: &Path, parts: &[&str]) -> bool {
    let mut p = root.to_path_buf();
    for name in parts {
        match child(&p, name) {
            Some(c) => p.push(c),
            None => return false,
        }
    }
    true
}

pub const LOADER_FILES: [&str; 2] = ["shimx64.efi", "grubx64.efi"];
const NOT_OTHER_SYSTEMS: [&str; 5] = ["boot", "microsoft", "systemd", "nixos", "linux"];

fn title(dir: &str) -> String {
    let mut c = dir.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => dir.to_string(),
    }
}

pub fn read_esp(root: &Path) -> Result<EspInfo> {
    let (free, _) =
        fs_space(root).with_context(|| format!("reading the free space of {}", root.display()))?;
    if fs::read_dir(root).is_err() {
        bail!("{} cannot be read", root.display());
    }
    let efi = child(root, "EFI").map(|e| root.join(e));
    let mut loaders = Vec::new();
    if let Some(efi) = &efi {
        let mut dirs = entries(efi);
        dirs.sort();
        for d in dirs {
            if NOT_OTHER_SYSTEMS.iter().any(|n| d.eq_ignore_ascii_case(n)) {
                continue;
            }
            if let Some(f) = LOADER_FILES.iter().find_map(|f| child(&efi.join(&d), f)) {
                loaders.push(Loader {
                    efi: format!("/EFI/{d}/{f}"),
                    title: title(&d),
                    dir: d,
                });
            }
        }
    }
    let nixos_entries = child(root, "loader")
        .and_then(|l| child(&root.join(&l), "entries").map(|e| (l, e)))
        .is_some_and(|(l, e)| {
            entries(&root.join(l).join(e))
                .iter()
                .any(|n| n.to_ascii_lowercase().starts_with("nixos"))
        });
    Ok(EspInfo {
        free,
        windows: has(root, &["EFI", "Microsoft", "Boot", "bootmgfw.efi"]),
        systemd_boot: has(root, &["EFI", "systemd"]),
        nixos: has(root, &["EFI", "nixos"]) || nixos_entries,
        loaders,
        mountpoint: None,
    })
}
