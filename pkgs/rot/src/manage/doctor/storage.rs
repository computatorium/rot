//! Free space, the EFI system partition and Apple Silicon boot files.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::common::fsutil::fs_space;
use crate::common::units::human_bytes;

use super::{BOOT, GC_HINT, Report, STORAGE, Status};

/// Free space below this fraction of a file system is reported.
const MIN_FREE_FRACTION: f64 = 0.15;
/// Free space on / or /nix below this fails: a system build will not fit.
const FAIL_FREE_BYTES: u64 = 1 << 30;
/// Free space on the ESP below this is reported / fails.
const ESP_WARN_BYTES: u64 = 100 << 20;
const ESP_FAIL_BYTES: u64 = 30 << 20;

/// Mount point of the EFI system partition: the first of /boot, /efi and
/// /boot/efi mounted with a FAT file system.
pub(super) fn esp_mount() -> Option<PathBuf> {
    let mounts = fs::read_to_string("/proc/self/mounts").ok()?;
    let fat: Vec<&str> = mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (_dev, dir, fstype) = (f.next()?, f.next()?, f.next()?);
            matches!(fstype, "vfat" | "msdos").then_some(dir)
        })
        .collect();
    ["/boot", "/efi", "/boot/efi"]
        .into_iter()
        .find(|c| fat.contains(c))
        .map(PathBuf::from)
}

pub(super) fn check_storage(r: &mut Report, esp: Option<&Path>) {
    let mut seen: Vec<(u64, &str)> = Vec::new();
    for path in ["/", "/nix"] {
        let name = format!("free space {path}");
        let dev = match fs::metadata(path) {
            Ok(m) => m.dev(),
            Err(e) => {
                r.warn(
                    STORAGE,
                    name,
                    format!("cannot read {path}: {e}"),
                    "check the mounts",
                );
                continue;
            }
        };
        if let Some((_, other)) = seen.iter().find(|(d, _)| *d == dev) {
            r.pass(STORAGE, name, format!("same file system as {other}"));
            continue;
        }
        seen.push((dev, path));
        match fs_space(Path::new(path)) {
            Ok((avail, total)) if total > 0 => {
                let fraction = avail as f64 / total as f64;
                let detail = format!(
                    "{} free of {} ({:.0}%)",
                    human_bytes(avail),
                    human_bytes(total),
                    fraction * 100.0
                );
                if avail < FAIL_FREE_BYTES {
                    r.fail(
                        STORAGE,
                        name,
                        format!("{detail}: too little for a system build"),
                        GC_HINT,
                    );
                } else if fraction < MIN_FREE_FRACTION {
                    r.warn(STORAGE, name, detail, GC_HINT);
                } else {
                    r.pass(STORAGE, name, detail);
                }
            }
            Ok(_) => r.skip(STORAGE, name, "the file system reports no size", None),
            Err(e) => r.warn(
                STORAGE,
                name,
                format!("statvfs failed: {e}"),
                "check the mounts",
            ),
        }
    }

    let Some(esp) = esp else {
        r.skip(
            STORAGE,
            "free space ESP",
            "no EFI system partition is mounted at /boot or /efi",
            Some("check fileSystems.\"/boot\" in hardware-configuration.nix"),
        );
        return;
    };
    let name = format!("free space {} (ESP)", esp.display());
    let esp_hint = format!(
        "{GC_HINT}; `boot.loader.systemd-boot.configurationLimit = 10;` keeps fewer kernels on the ESP"
    );
    match fs_space(esp) {
        Ok((avail, total)) => {
            let detail = format!("{} free of {}", human_bytes(avail), human_bytes(total));
            if avail < ESP_FAIL_BYTES {
                r.fail(
                    STORAGE,
                    name,
                    format!("{detail}: the next kernel and initrd may not fit"),
                    esp_hint,
                );
            } else if avail < ESP_WARN_BYTES {
                r.warn(STORAGE, name, detail, esp_hint);
            } else {
                r.pass(STORAGE, name, detail);
            }
        }
        Err(e) => r.warn(
            STORAGE,
            name,
            format!("statvfs failed: {e}"),
            "check the ESP mount",
        ),
    }
}

pub(super) fn check_apple_boot(r: &mut Report, esp: Option<&Path>) {
    let Some(esp) = esp else {
        r.fail(
            BOOT,
            "ESP",
            "no EFI system partition is mounted at /boot",
            "the Mac loads m1n1 and the firmware from this installation's ESP; check \
             fileSystems.\"/boot\" in hardware-configuration.nix",
        );
        return;
    };
    let files: [(&str, &str, Status, &str); 3] = [
        (
            "m1n1 boot.bin",
            "m1n1/boot.bin",
            Status::Fail,
            "without it the Mac cannot start this installation; restore it from \
             m1n1/boot.bin.known-good as /run/current-system/sw/share/doc/rot/recovery.md describes, or run \
             `sudo nixos-rebuild boot --install-bootloader --flake /etc/nixos`",
        ),
        (
            "m1n1 known-good",
            "m1n1/boot.bin.known-good",
            Status::Warn,
            "it is written after a complete boot; restart once into the current generation",
        ),
        (
            "peripheral firmware",
            "vendorfw/firmware.cpio",
            Status::Fail,
            "Wi-Fi, Bluetooth and other devices need it: in macOS run the Asahi installer and \
             choose \"Rebuild vendor firmware package\" (/run/current-system/sw/share/doc/rot/install-apple-silicon.md)",
        ),
    ];
    for (name, rel, missing_status, hint) in files {
        let path = esp.join(rel);
        match fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() > 0 => {
                r.pass(
                    BOOT,
                    name,
                    format!("{} ({})", path.display(), human_bytes(m.len())),
                );
            }
            Ok(_) => r.add(
                BOOT,
                name,
                missing_status,
                format!("{} is empty or not a file", path.display()),
                Some(hint.to_string()),
            ),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => r.skip(
                BOOT,
                name,
                format!("{} is readable by root only", esp.display()),
                Some("run `sudo rot doctor` to check the boot files"),
            ),
            Err(e) if e.kind() == ErrorKind::NotFound => r.add(
                BOOT,
                name,
                missing_status,
                format!("{} is missing", path.display()),
                Some(hint.to_string()),
            ),
            Err(e) => r.warn(
                BOOT,
                name,
                format!("{}: {e}", path.display()),
                "check the ESP",
            ),
        }
    }
}
