//! Read-only inspection of what installing next to another system may use:
//! how far NTFS and ext4 file systems can shrink (and whether they are safe to
//! touch at all), what is on the EFI system partitions, and which devices a
//! running system holds.
//!
//! The data types and parsers are pure; [`run`] performs the probes. Probes
//! that need root go through [`Elevation`]; when it is unavailable they are
//! skipped and the planner refuses whatever depends on them.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation};
use serde::{Deserialize, Serialize};

use crate::lsblk::{BlockDev, Disk, Storage, gpt};

/// A file system Rot knows how to shrink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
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

    pub fn name(self) -> &'static str {
        match self {
            ShrinkFs::Ntfs => "NTFS",
            ShrinkFs::Ext4 => "ext4",
        }
    }
}

/// What inspecting a shrinkable file system found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsState {
    /// Healthy; the smallest size in bytes it can be shrunk to.
    Shrinkable { min: u64 },
    /// NTFS with a hibernation or Fast Startup image.
    Hibernated,
    /// Not cleanly unmounted, marked for a check, or inconsistent.
    Dirty(String),
    /// Could not be inspected or the tool refused it.
    Refused(String),
}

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
    /// `EFI/rot` exists: another Rot installation boots from this partition.
    pub rot: bool,
    /// `EFI/arch` or Arch loader entries exist.
    pub arch: bool,
    /// Other systems' loaders, for messages and chainloading.
    pub loaders: Vec<Loader>,
    /// Every directory under `EFI/`, as stored.
    pub efi_dirs: Vec<String>,
    /// `loader/entries` holds entries that are not Rot's.
    pub foreign_entries: bool,
}

impl EspInfo {
    /// Anything of another system on it: loaders, `EFI/*` directories other
    /// than Rot's (the removable-media fallback `EFI/BOOT` counts only when
    /// `count_fallback`), or boot-loader entries that are not Rot's.
    pub fn foreign(&self, count_fallback: bool) -> bool {
        self.windows
            || self.arch
            || self.systemd_boot
            || self.foreign_entries
            || !self.loaders.is_empty()
            || self.efi_dirs.iter().any(|d| {
                !d.eq_ignore_ascii_case("rot")
                    && (count_fallback || !d.eq_ignore_ascii_case("boot"))
            })
    }

    /// Shared with another system: kernels must never be put on it.
    pub fn shared(&self) -> bool {
        self.foreign(true)
    }
}

/// Everything learned beyond lsblk. Keys are device paths as lsblk reported them
/// in the same snapshot.
#[derive(Clone, Debug, Default)]
pub struct Inspection {
    /// Devices a running system holds (exclusive open refused, or sysfs holders),
    /// with the reason; found even when mounts are not visible here.
    pub held: BTreeMap<String, String>,
    pub fs: BTreeMap<String, FsState>,
    pub esps: BTreeMap<String, Result<EspInfo, String>>,
}

/// Partitions never offered for shrinking.
pub fn system_partition(p: &BlockDev) -> bool {
    [
        gpt::ESP,
        gpt::XBOOTLDR,
        gpt::WINDOWS_RECOVERY,
        gpt::MS_RESERVED,
        gpt::BIOS_BOOT,
    ]
    .iter()
    .any(|t| p.parttype_is(t))
        || p.is_apple_type()
        || matches!(p.fstype.as_deref(), None | Some("swap"))
}

/// Exit codes of `ntfs-3g.probe` (NTFS_VOLUME_* in ntfs-3g's volume.h).
pub fn ntfs_probe_state(code: Option<i32>) -> Option<FsState> {
    Some(match code? {
        0 => return None,
        12 => FsState::Refused("not a valid NTFS file system".into()),
        13 => FsState::Dirty("the NTFS file system is inconsistent; run chkdsk in Windows".into()),
        14 => FsState::Hibernated,
        15 => FsState::Dirty(
            "Windows was not shut down cleanly; start Windows and shut it down fully (hold Shift while choosing Shut down)".into(),
        ),
        16 => FsState::Refused("the file system is in use".into()),
        17 => FsState::Refused("it is part of a RAID set".into()),
        19 => FsState::Refused("it could not be read with the installer's privileges".into()),
        _ => FsState::Refused("the NTFS file system cannot be opened safely".into()),
    })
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

/// State from `ntfsresize --info` output and exit status.
pub fn ntfsresize_state(text: &str, success: bool) -> FsState {
    if text.contains("hibernat") || text.contains("Windows is hibernated") {
        return FsState::Hibernated;
    }
    if text.contains("scheduled for check") || text.contains("is marked dirty") {
        return FsState::Dirty(
            "Windows marked the file system for a check; run chkdsk /f in Windows".into(),
        );
    }
    if !success {
        return FsState::Refused(format!("ntfsresize refused it: {}", first_line(text)));
    }
    match parse_ntfsresize_info(text) {
        Some(min) => FsState::Shrinkable { min },
        None => FsState::Refused("ntfsresize reported no minimum size".into()),
    }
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

/// `Filesystem state:` from `dumpe2fs -h`; anything but "clean" is dirty.
pub fn ext4_dirty(dumpe2fs_h: &str) -> Option<String> {
    let state = dumpe2fs_h
        .lines()
        .find_map(|l| l.strip_prefix("Filesystem state:"))?
        .trim();
    (state != "clean").then(|| {
        format!("the file system state is \"{state}\"; start the system that uses it and shut it down normally")
    })
}

fn first_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no message")
        .to_string()
}

/// Directories under `EFI/` that are not other systems' loaders.
const NOT_OTHER_SYSTEMS: [&str; 7] = [
    "boot",
    "microsoft",
    "systemd",
    "linux",
    "arch",
    "rot",
    "tools",
];
pub const LOADER_FILES: [&str; 4] = ["shimx64.efi", "grubx64.efi", "shimaa64.efi", "grubaa64.efi"];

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

fn title(dir: &str) -> String {
    let mut c = dir.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => dir.to_string(),
    }
}

/// Read what is on a mounted ESP (directory listing only). `free` is filled by the caller.
pub fn read_esp(root: &Path) -> Result<EspInfo> {
    if fs::read_dir(root).is_err() {
        bail!("{} cannot be read", root.display());
    }
    let efi = child(root, "EFI").map(|e| root.join(e));
    let mut loaders = Vec::new();
    let mut efi_dirs = Vec::new();
    if let Some(efi) = &efi {
        let mut dirs = entries(efi);
        dirs.sort();
        efi_dirs = dirs.clone();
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
    let loader_entries: Vec<String> = child(root, "loader")
        .and_then(|l| child(&root.join(&l), "entries").map(|e| root.join(l).join(e)))
        .map(|p| entries(&p))
        .unwrap_or_default();
    let entry_starts = |pfx: &str| {
        loader_entries
            .iter()
            .any(|n| n.to_ascii_lowercase().starts_with(pfx))
    };
    Ok(EspInfo {
        free: 0,
        windows: has(root, &["EFI", "Microsoft", "Boot", "bootmgfw.efi"]),
        systemd_boot: has(root, &["EFI", "systemd"]),
        rot: has(root, &["EFI", "rot"]) || entry_starts("rot"),
        arch: has(root, &["EFI", "arch"]) || entry_starts("arch"),
        loaders,
        efi_dirs,
        foreign_entries: loader_entries
            .iter()
            .any(|n| !n.to_ascii_lowercase().starts_with("rot")),
    })
}

/// A private, freshly created directory (mkdtemp semantics: random name,
/// creation fails if it exists, mode 0700). Dropping it removes the directory
/// if it is empty and not a mount point; it is never removed recursively.
#[derive(Debug)]
pub struct PrivateDir {
    path: PathBuf,
}

impl PrivateDir {
    /// Create `<parent>/<prefix>XXXXXXXXXXXXXXXX`.
    pub fn new_in(parent: &Path, prefix: &str) -> Result<PrivateDir> {
        let mut last = None;
        for _ in 0..16 {
            let mut b = [0u8; 8];
            fs::File::open("/dev/urandom")
                .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
                .context("reading /dev/urandom")?;
            let name: String = b.iter().map(|x| format!("{x:02x}")).collect();
            let path = parent.join(format!("{prefix}{name}"));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let meta = fs::symlink_metadata(&path)?;
                    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
                        bail!("{} is not a private directory", path.display());
                    }
                    return Ok(PrivateDir { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
            }
        }
        Err(last
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("no name")))
        .context("creating a private temporary directory")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        // Fails harmlessly (EBUSY/ENOTEMPTY) if something is still mounted on it.
        let _ = fs::remove_dir(&self.path);
    }
}

/// Whether the kernel refuses exclusive access to a block device because
/// something holds it (a mount in any namespace, device mapper, RAID). Needs
/// root; reports `false` otherwise.
pub fn held_exclusive(dev: &str) -> bool {
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_EXCL)
        .open(dev)
        .is_err_and(|e| e.raw_os_error() == Some(libc::EBUSY))
}

/// Holders listed in sysfs (readable unprivileged).
pub fn sysfs_holders(kname: &str) -> Vec<String> {
    let mut v = entries(&Path::new("/sys/class/block").join(kname).join("holders"));
    v.sort();
    v
}

/// Options for [`run`].
#[derive(Clone, Copy, Debug)]
pub struct InspectOptions {
    /// How privileged read-only probes (ntfsresize --info, resize2fs -P,
    /// mounting an ESP read-only) gain root. `Elevation::None` when not root
    /// skips them.
    pub elevation: Elevation,
}

fn can_elevate(e: Elevation) -> bool {
    rot_sys::tools::is_root() || matches!(e, Elevation::Sudo { .. })
}

/// Run the read-only inspections for every disk.
pub fn run(storage: &Storage, opts: InspectOptions, cancel: &CancelToken) -> Inspection {
    let mut out = Inspection::default();
    let root = rot_sys::tools::is_root();
    for p in storage.disks.iter().flat_map(|d| &d.parts) {
        let holders = sysfs_holders(&p.kname);
        if !holders.is_empty() {
            out.held
                .insert(p.path.clone(), format!("held by {}", holders.join(", ")));
        } else if root && held_exclusive(&p.path) {
            out.held
                .insert(p.path.clone(), "in use by the running system".into());
        }
    }
    if !can_elevate(opts.elevation) {
        return out;
    }
    for disk in &storage.disks {
        inspect_disk(disk, storage, opts, cancel, &mut out);
    }
    out
}

fn inspect_disk(
    disk: &Disk,
    storage: &Storage,
    opts: InspectOptions,
    cancel: &CancelToken,
    out: &mut Inspection,
) {
    if disk.dev.pttype.as_deref() != Some("gpt") {
        return;
    }
    for esp in disk.parts.iter().filter(|p| p.is_esp_type()) {
        if esp.fstype.as_deref() == Some("vfat") && !out.held.contains_key(&esp.path) {
            out.esps.insert(
                esp.path.clone(),
                esp_info(esp, opts.elevation, cancel).map_err(|e| format!("{e:#}")),
            );
        }
    }
    for p in disk.parts.iter().filter(|p| !system_partition(p)) {
        if out.held.contains_key(&p.path) || !storage.partition_busy(p).is_empty() {
            continue;
        }
        if let Some(fs) = ShrinkFs::of(p.fstype.as_deref()) {
            let state = match fs {
                ShrinkFs::Ntfs => ntfs_state(&p.path, opts.elevation, cancel),
                ShrinkFs::Ext4 => ext4_state(&p.path, opts.elevation, cancel),
            }
            .unwrap_or_else(|e| FsState::Refused(format!("could not be inspected: {e:#}")));
            out.fs.insert(p.path.clone(), state);
        }
    }
}

fn ntfs_state(dev: &str, e: Elevation, cancel: &CancelToken) -> Result<FsState> {
    let probe = Cmd::tool("ntfs-3g.probe")?
        .args(["--readwrite", dev])
        .elevate(e)
        .capture(cancel)?;
    if let Some(state) = ntfs_probe_state(probe.status.code()) {
        return Ok(state);
    }
    let info = Cmd::tool("ntfsresize")?
        .args(["--info", "--no-progress-bar", dev])
        .elevate(e)
        .capture(cancel)?;
    let text = format!("{}\n{}", info.stdout_str(), info.stderr_str());
    Ok(ntfsresize_state(&text, info.success()))
}

fn ext4_state(dev: &str, e: Elevation, cancel: &CancelToken) -> Result<FsState> {
    let h = Cmd::tool("dumpe2fs")?
        .args(["-h", dev])
        .elevate(e)
        .capture(cancel)?;
    if !h.success() {
        return Ok(FsState::Refused(format!(
            "dumpe2fs could not read it: {}",
            first_line(&h.stderr_str())
        )));
    }
    if let Some(why) = ext4_dirty(&h.stdout_str()) {
        return Ok(FsState::Dirty(why));
    }
    let p = Cmd::tool("resize2fs")?
        .args(["-P", dev])
        .elevate(e)
        .capture(cancel)?;
    if !p.success() {
        let text = format!("{}\n{}", p.stderr_str(), p.stdout_str());
        return Ok(if text.contains("e2fsck") {
            FsState::Dirty("the file system needs a check; start the system that uses it and shut it down normally".into())
        } else {
            FsState::Refused(format!("resize2fs refused it: {}", first_line(&text)))
        });
    }
    Ok(match parse_ext4_min(&p.stdout_str(), &h.stdout_str()) {
        Some(min) => FsState::Shrinkable { min },
        None => FsState::Refused("its minimum size could not be determined".into()),
    })
}

fn esp_info(esp: &BlockDev, e: Elevation, cancel: &CancelToken) -> Result<EspInfo> {
    if let Some(m) = esp.mountpoints.first() {
        let mut info = read_esp(Path::new(m))?;
        info.free = rot_sys::fsutil::free_bytes(Path::new(m))?;
        return Ok(info);
    }
    let meta = fs::metadata("/proc/self").context("reading /proc/self")?;
    let options = format!(
        "nodev,nosuid,noexec,uid={},gid={},umask=0077",
        meta.uid(),
        meta.gid()
    );
    with_mounted_ro(&esp.path, "vfat", &options, e, cancel, |dir| {
        let mut i = read_esp(dir)?;
        i.free = rot_sys::fsutil::free_bytes(dir)?;
        Ok(i)
    })
}

/// Mount `device` read-only (`ro,<options>`) on a private temporary
/// directory, call `f` with it, and unmount. The unmount runs even when `f`
/// fails or the token is cancelled; if it fails, the directory is kept and
/// the error says where the device is still mounted.
pub fn with_mounted_ro<T>(
    device: &str,
    fstype: &str,
    options: &str,
    e: Elevation,
    cancel: &CancelToken,
    f: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    // Resolve both tools before creating or mounting anything, so that every
    // path after a successful mount reaches the unmount.
    let mount = Cmd::tool("mount")?;
    let umount = Cmd::tool("umount")?;
    let tmp = PrivateDir::new_in(&std::env::temp_dir(), "rot-ro-")?;
    let dir = tmp.path().to_path_buf();
    let opts = if options.is_empty() {
        "ro".to_string()
    } else {
        format!("ro,{options}")
    };
    mount
        .args(["-t", fstype, "-o", opts.as_str(), device])
        .arg(&dir)
        .elevate(e)
        .run_checked(cancel, &format!("mounting {device} read-only"))?;
    let result = f(&dir);
    // A fresh token: cleanup runs even when the caller was cancelled.
    let unmounted = umount
        .arg(&dir)
        .elevate(e)
        .run_checked(&CancelToken::new(), &format!("unmounting {device}"));
    if let Err(err) = unmounted {
        // Keep the directory (dropping `tmp` cannot remove a mount point).
        return Err(err.context(format!("{device} is still mounted at {}", dir.display())));
    }
    drop(tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntfs_states() {
        assert_eq!(ntfs_probe_state(Some(0)), None);
        assert_eq!(ntfs_probe_state(Some(14)), Some(FsState::Hibernated));
        assert!(matches!(
            ntfs_probe_state(Some(15)),
            Some(FsState::Dirty(_))
        ));
        let ok = "ntfsresize v2022.10.3\nYou might resize at 64424509440 bytes or 64425 MB (freeing 100000 MB).\n";
        assert_eq!(
            ntfsresize_state(ok, true),
            FsState::Shrinkable { min: 64424509440 }
        );
        assert!(matches!(
            ntfsresize_state("NTFS is marked dirty", false),
            FsState::Dirty(_)
        ));
        assert_eq!(
            ntfsresize_state("Windows is hibernated, refused to mount.", false),
            FsState::Hibernated
        );
    }

    #[test]
    fn ext4_parsers() {
        let p = "Estimated minimum size of the filesystem: 1048576\n";
        let h = "Filesystem state:         clean\nBlock size:               4096\n";
        assert_eq!(parse_ext4_min(p, h), Some(4 * 1024 * 1024 * 1024));
        assert_eq!(ext4_dirty(h), None);
        assert!(ext4_dirty("Filesystem state:         not clean\n").is_some());
    }
}
