use anyhow::{Context, Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::hw::system::{self, Platform};
use rot_sys::process::{Cmd, Elevation};
use serde::{Deserialize, Serialize};

use crate::inspect::{self, InspectOptions, Inspection};
use crate::lsblk::{self, LSBLK_COLUMNS, Storage};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Firmware {
    Uefi,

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

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub storage: Storage,
    pub inspection: Inspection,
    pub platform: Platform,
    pub firmware: Firmware,

    pub efi32: bool,

    pub boot_disk: Option<String>,

    pub asahi_esp: Option<String>,
}

impl Snapshot {
    pub fn from_lsblk_json(json: &str, platform: Platform, firmware: Firmware) -> Result<Self> {
        Ok(Snapshot {
            storage: lsblk::assemble(lsblk::parse_lsblk(json)?),
            inspection: Inspection::default(),
            platform,
            firmware,
            efi32: false,
            boot_disk: None,
            asahi_esp: None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DiscoverOptions {
    pub inspect: bool,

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
    let efi32 = firmware == Firmware::Uefi
        && rot_sys::fsutil::read_capped(
            std::path::Path::new("/sys/firmware/efi/fw_platform_size"),
            64,
        )
        .is_ok_and(|s| s.trim() == "32");
    Ok(Snapshot {
        asahi_esp: (platform == Platform::AppleSilicon)
            .then(system::asahi_esp_partuuid)
            .flatten(),
        storage,
        inspection,
        platform,
        firmware,
        efi32,
        boot_disk,
    })
}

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
