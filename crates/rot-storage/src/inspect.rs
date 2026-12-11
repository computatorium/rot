use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation};
use serde::{Deserialize, Serialize};

use crate::lsblk::{BlockDev, Disk, Storage, gpt};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsState {
    Shrinkable { min: u64 },

    Hibernated,

    Dirty(String),

    Refused(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loader {
    pub dir: String,

    pub efi: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EspInfo {
    pub free: u64,
    pub windows: bool,
    pub systemd_boot: bool,

    pub loader_conf: bool,

    pub loader_dir: bool,

    pub rot: bool,

    pub arch: bool,

    pub loaders: Vec<Loader>,

    pub efi_dirs: Vec<String>,

    pub foreign_entries: bool,

    pub fallback: bool,
}

impl EspInfo {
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

    pub fn shared(&self) -> bool {
        self.foreign(true)
    }

    pub fn chainload(&self) -> Vec<Loader> {
        let mut v = Vec::new();
        if self.windows {
            v.push(Loader {
                dir: "Microsoft".into(),
                efi: "/EFI/Microsoft/Boot/bootmgfw.efi".into(),
                title: "Windows Boot Manager".into(),
            });
        }
        v.extend(self.loaders.iter().cloned());
        v
    }

    pub fn systems(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.windows {
            v.push("Windows".to_string());
        }
        if self.arch {
            v.push("Arch Linux".into());
        }
        v.extend(self.loaders.iter().map(|l| l.title.clone()));
        if self.foreign_entries && !self.arch {
            v.push("the systems in its systemd-boot menu".into());
        }
        v
    }
}

#[derive(Clone, Debug, Default)]
pub struct Inspection {
    pub held: BTreeMap<String, String>,
    pub fs: BTreeMap<String, FsState>,
    pub esps: BTreeMap<String, Result<EspInfo, String>>,

    pub systems: BTreeMap<String, String>,

    pub interrupted: BTreeMap<String, String>,
}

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
        loader_conf: has(root, &["loader", "loader.conf"]),
        loader_dir: has(root, &["loader"]),
        rot: has(root, &["EFI", "rot"]) || entry_starts("rot"),
        arch: has(root, &["EFI", "arch"]) || entry_starts("arch"),
        loaders,
        efi_dirs,
        foreign_entries: loader_entries
            .iter()
            .any(|n| !n.to_ascii_lowercase().starts_with("rot")),
        fallback: crate::receipt::FALLBACK_LOADERS
            .iter()
            .any(|f| has(root, &["EFI", "BOOT", f])),
    })
}

#[derive(Debug)]
pub struct PrivateDir {
    path: PathBuf,
}

impl PrivateDir {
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
        let _ = fs::remove_dir(&self.path);
    }
}

pub fn held_exclusive(dev: &str) -> bool {
    rot_sys::fsutil::open_exclusive(Path::new(dev))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::ResourceBusy)
}

pub fn sysfs_holders(kname: &str) -> Vec<String> {
    let mut v = entries(&Path::new("/sys/class/block").join(kname).join("holders"));
    v.sort();
    v
}

#[derive(Clone, Copy, Debug)]
pub struct InspectOptions {
    pub elevation: Elevation,
}

fn can_elevate(e: Elevation) -> bool {
    rot_sys::tools::is_root() || matches!(e, Elevation::Sudo { .. })
}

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

pub fn ro_options(fstype: &str) -> &'static str {
    match fstype {
        "btrfs" => "nodev,nosuid,noexec,subvolid=5",
        "ext4" | "ext3" => "nodev,nosuid,noexec,noload",
        "xfs" => "nodev,nosuid,noexec,norecovery",
        _ => "nodev,nosuid,noexec",
    }
}

pub fn system_roots(dir: &Path, fstype: &str) -> Vec<PathBuf> {
    if fstype == "btrfs" {
        vec![dir.join(crate::snapshot::ROOT_SUBVOL), dir.to_path_buf()]
    } else {
        vec![dir.to_path_buf()]
    }
}

fn os_name(root: &Path) -> Option<String> {
    if has(root, &["Windows", "System32"]) {
        return Some("Windows".into());
    }
    let text = ["etc/os-release", "usr/lib/os-release"]
        .iter()
        .find_map(|p| rot_sys::fsutil::read_capped(&root.join(p), 1 << 16).ok())?;
    let field = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_string())
            .filter(|v| !v.is_empty())
    };
    Some(
        field("PRETTY_NAME")
            .or_else(|| field("NAME"))
            .unwrap_or_else(|| "a Linux system".into()),
    )
}

struct Found {
    os: Option<String>,
    interrupted: Option<String>,
}

fn installed_system(p: &BlockDev, e: Elevation, cancel: &CancelToken) -> Result<Found> {
    let fstype = p.fstype.as_deref().unwrap_or_default();
    let drivers: &[&str] = if fstype == "ntfs" {
        &["ntfs3", "ntfs-3g"]
    } else {
        &[fstype]
    };
    let mut last = None;
    for driver in drivers {
        let found = with_mounted_ro(&p.path, driver, ro_options(fstype), e, cancel, |dir| {
            let roots = system_roots(dir, fstype);
            let receipt = crate::receipt::RECEIPT_PATH.trim_start_matches('/');
            Ok(Found {
                os: roots.iter().find_map(|r| os_name(r)),
                interrupted: roots
                    .iter()
                    .find_map(|r| crate::receipt::Receipt::load(&r.join(receipt)).ok())
                    .filter(|r| r.state == crate::receipt::ReceiptState::Installing)
                    .map(|r| r.created),
            })
        });
        match found {
            Ok(f) => return Ok(f),
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("{} has no file system type", p.path)))
}

const SYSTEM_FS: [&str; 6] = ["ntfs", "ext4", "ext3", "btrfs", "xfs", "f2fs"];

fn inspect_disk(
    disk: &Disk,
    storage: &Storage,
    opts: InspectOptions,
    cancel: &CancelToken,
    out: &mut Inspection,
) {
    for p in disk.parts.iter().filter(|p| {
        !system_partition(p)
            && SYSTEM_FS.contains(&p.fstype.as_deref().unwrap_or_default())
            && !out.held.contains_key(&p.path)
            && storage.partition_busy(p).is_empty()
    }) {
        if let Ok(found) = installed_system(p, opts.elevation, cancel) {
            if let Some(os) = found.os {
                out.systems.insert(p.path.clone(), os);
            }
            if let Some(created) = found.interrupted {
                out.interrupted.insert(p.path.clone(), created);
            }
        }
    }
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

pub fn with_mounted_ro<T>(
    device: &str,
    fstype: &str,
    options: &str,
    e: Elevation,
    cancel: &CancelToken,
    f: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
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

    let unmounted = umount
        .arg(&dir)
        .elevate(e)
        .run_checked(&CancelToken::new(), &format!("unmounting {device}"));
    if let Err(err) = unmounted {
        return Err(err.context(format!("{device} is still mounted at {}", dir.display())));
    }
    drop(tmp);
    result
}
