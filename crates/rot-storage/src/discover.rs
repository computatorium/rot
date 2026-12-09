//! Discovery: one function runs every read-only probe into a [`Snapshot`];
//! everything else in this crate takes `&Snapshot`.

use anyhow::{Context, Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::hw::system::{self, Platform};
use rot_sys::process::{Cmd, Elevation};
use serde::{Deserialize, Serialize};

use crate::inspect::{self, InspectOptions, Inspection};
use crate::lsblk::{self, LSBLK_COLUMNS, Storage};

/// How the running system was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Firmware {
    Uefi,
    /// Legacy BIOS (or a CSM), PC only.
    Bios,
}

impl Firmware {
    pub fn id(self) -> &'static str {
        match self {
            Firmware::Uefi => "uefi",
            Firmware::Bios => "bios",
        }
    }
}

/// Everything planning needs to know about the machine's storage, captured at
/// one moment.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub storage: Storage,
    pub inspection: Inspection,
    pub platform: Platform,
    pub firmware: Firmware,
    /// Kernel name of the disk the live system was started from, if known.
    pub boot_disk: Option<String>,
    /// PARTUUID of the ESP the Asahi boot chain reports (Apple Silicon only).
    pub asahi_esp: Option<String>,
}

impl Snapshot {
    /// A snapshot from lsblk JSON alone (no inspections), for tests and tools.
    pub fn from_lsblk_json(json: &str, platform: Platform, firmware: Firmware) -> Result<Self> {
        Ok(Snapshot {
            storage: lsblk::assemble(lsblk::parse_lsblk(json)?),
            inspection: Inspection::default(),
            platform,
            firmware,
            boot_disk: None,
            asahi_esp: None,
        })
    }
}

/// Options for [`discover`].
#[derive(Clone, Copy, Debug)]
pub struct DiscoverOptions {
    /// Run the file-system and ESP inspections (some need root).
    pub inspect: bool,
    /// How privileged, read-only inspections gain root.
    pub elevation: Elevation,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        DiscoverOptions {
            inspect: true,
            elevation: Elevation::None,
        }
    }
}

/// Run `lsblk` and the read-only inspections. Never writes to any device.
pub fn discover(opts: DiscoverOptions, cancel: &CancelToken) -> Result<Snapshot> {
    let (sys, known) = system::system_string();
    let machine = system::machine_info();
    let Some(platform) = system::platform(known, &machine) else {
        bail!("this architecture ({sys}) is not supported");
    };
    let firmware = if system::uefi_booted() {
        Firmware::Uefi
    } else {
        Firmware::Bios
    };
    let out = Cmd::tool("lsblk")?
        .args(["--json", "--bytes", "--list", "--output", LSBLK_COLUMNS])
        .run_checked(cancel, "lsblk")?;
    let storage = lsblk::assemble(lsblk::parse_lsblk(&out.stdout_str())?);
    // Apple Silicon too: reusing the Asahi ESP needs its contents inspected.
    let inspection = if opts.inspect {
        inspect::run(
            &storage,
            InspectOptions {
                elevation: opts.elevation,
            },
            cancel,
        )
    } else {
        let mut i = Inspection::default();
        for p in storage.disks.iter().flat_map(|d| &d.parts) {
            let h = inspect::sysfs_holders(&p.kname);
            if !h.is_empty() {
                i.held
                    .insert(p.path.clone(), format!("held by {}", h.join(", ")));
            }
        }
        i
    };
    let cmdline = rot_sys::fsutil::read_capped(std::path::Path::new("/proc/cmdline"), 1 << 16)
        .context("reading /proc/cmdline")?;
    let boot_disk = boot_disk(&cmdline, &storage);
    Ok(Snapshot {
        asahi_esp: (platform == Platform::AppleSilicon)
            .then(system::asahi_esp_partuuid)
            .flatten(),
        storage,
        inspection,
        platform,
        firmware,
        boot_disk,
    })
}

/// The disk the live system booted from: the archiso medium named on the
/// kernel command line (`archisodevice=`, `archisolabel=`,
/// `archisosearchuuid=`), or the disk holding the archiso boot mount, or `/`.
pub fn boot_disk(cmdline: &str, storage: &Storage) -> Option<String> {
    let arg = |key: &str| {
        cmdline
            .split_whitespace()
            .find_map(|w| w.strip_prefix(key)?.strip_prefix('='))
            .map(str::to_string)
    };
    let by = |f: &dyn Fn(&lsblk::BlockDev) -> bool| {
        storage
            .all
            .iter()
            .find(|d| f(d))
            .and_then(|d| storage.top_disk_of(&d.kname))
            .map(|d| d.dev.kname.clone())
    };
    let by_label = |l: &str| by(&|d: &lsblk::BlockDev| d.label.as_deref() == Some(l));
    let by_uuid = |u: &str| {
        by(&|d: &lsblk::BlockDev| d.uuid.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(u)))
    };
    if let Some(dev) = arg("archisodevice") {
        let found = if let Some(l) = dev.strip_prefix("/dev/disk/by-label/") {
            by_label(l)
        } else if let Some(u) = dev.strip_prefix("/dev/disk/by-uuid/") {
            by_uuid(u)
        } else {
            by(&|d: &lsblk::BlockDev| d.path == dev)
        };
        if found.is_some() {
            return found;
        }
    }
    if let Some(found) = arg("archisosearchuuid").and_then(|u| by_uuid(&u)) {
        return Some(found);
    }
    if let Some(found) = arg("archisolabel").and_then(|l| by_label(&l)) {
        return Some(found);
    }
    by(&|d: &lsblk::BlockDev| {
        d.mountpoints
            .iter()
            .any(|m| m == "/run/archiso/bootmnt" || m == "/")
    })
}
