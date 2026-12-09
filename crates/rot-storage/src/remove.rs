//! Removing an installation from the live medium, driven by its receipt:
//! `plan_removal(&Receipt, &Snapshot, &[EfiEntry]) -> Result<Removal, Refusal>`.
//!
//! Only what the receipt names *and* rediscovery confirms
//! ([`crate::ownership_check`]) is touched:
//!
//! * partitions Rot created: signatures wiped, then deleted from the table;
//! * partitions Rot formatted but did not create (manual mode's root): signatures wiped, the
//!   partition entry stays;
//! * an EFI system partition Rot did not create: only the receipt's paths (`EFI/rot/…`) are
//!   deleted, and `EFI/rot` itself when it is then empty;
//! * firmware boot entries whose loader lies on a deleted partition or under `\EFI\rot\` of the
//!   shared ESP (efibootmgr also drops them from `BootOrder`);
//! * legacy BIOS: GRUB's boot code in the first 440 bytes of the disk Rot erased.
//!
//! Everything else the receipt names but the machine does not confirm is
//! listed and left alone. Like installation, the plan has a digest that the
//! confirmation binds; [`revalidate_removal`] recomputes it from a fresh
//! snapshot immediately before the steps run. Freed space stays unallocated
//! (a shrunk Windows partition is not grown back).

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation};
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::discover::{Firmware, Snapshot};
use crate::lsblk::Disk;
use crate::plan::{DiskIdentity, Role};
use crate::receipt::{OwnedResource, Receipt, ownership_check};
use crate::refusal::Refusal;
use crate::steps::Step;
use crate::units::human_bytes;
use crate::verify::{DeviceCheck, DiskCheck, PartCheck};

pub const REMOVAL_SCHEMA: u32 = 1;
/// Where the steps mount a shared ESP to delete Rot's files.
pub const ESP_MOUNT: &str = "/run/rot-remove/esp";

/// A firmware boot entry (`efibootmgr` output).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfiEntry {
    /// `0003` in `Boot0003`.
    pub number: String,
    pub label: String,
    /// PARTUUID of the `HD(…,GPT,<partuuid>,…)` device path, lower case.
    pub partuuid: Option<String>,
    /// The loader path (`\EFI\rot\grubx64.efi`).
    pub path: Option<String>,
}

/// Parse `efibootmgr` (or `efibootmgr -v`) output.
pub fn parse_efibootmgr(text: &str) -> Vec<EfiEntry> {
    text.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("Boot")?;
            let number = rest.get(..4)?;
            if !number.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let rest = rest[4..]
                .strip_prefix('*')
                .unwrap_or(&rest[4..])
                .trim_start();
            let (label, dp) = match rest.find('\t') {
                Some(i) => (&rest[..i], &rest[i + 1..]),
                None => match rest.find("HD(") {
                    Some(i) => (&rest[..i], &rest[i..]),
                    None => (rest, ""),
                },
            };
            let partuuid = dp.find("HD(").and_then(|i| {
                let inner = &dp[i + 3..];
                let inner = &inner[..inner.find(')')?];
                inner
                    .split(',')
                    .nth(2)
                    .filter(|u| crate::request::is_uuid(u))
                    .map(str::to_ascii_lowercase)
            });
            let path = if let Some(i) = dp.find("File(") {
                let inner = &dp[i + 5..];
                inner.find(')').map(|j| inner[..j].to_string())
            } else {
                dp.find(")/\\").map(|i| {
                    dp[i + 2..]
                        .split(|c: char| c.is_whitespace())
                        .next()
                        .unwrap_or_default()
                        .to_string()
                })
            };
            Some(EfiEntry {
                number: number.to_ascii_uppercase(),
                label: label.trim().to_string(),
                partuuid,
                path,
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartRemoval {
    pub role: Role,
    pub partuuid: String,
    pub path: String,
    pub size: u64,
    pub fstype: Option<String>,
    /// Deleted from the table (Rot created it), else only wiped.
    pub delete: bool,
    pub check: PartCheck,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EspFiles {
    pub check: PartCheck,
    /// Relative to the ESP root, each accepted by [`crate::receipt::esp_path_ok`].
    pub paths: Vec<String>,
}

/// A reviewed, digest-bound removal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub schema: u32,
    pub receipt: Receipt,
    pub firmware: Firmware,
    pub disks: Vec<DiskIdentity>,
    pub partitions: Vec<PartRemoval>,
    pub esp_files: Option<EspFiles>,
    pub efi_entries: Vec<EfiEntry>,
    /// Legacy BIOS: the disk whose boot code GRUB wrote.
    pub bios_boot_code: Option<DiskCheck>,
    /// What the receipt names but this machine does not confirm (left alone).
    pub unconfirmed: Vec<String>,
}

impl Removal {
    #[allow(clippy::expect_used)] // plain data: strings, integers, Vecs; serde_json cannot fail
    pub fn digest(&self) -> String {
        let bytes = serde_json::to_vec(self).expect("a removal plan always serializes");
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![format!(
            "Remove the Rot installation of {} (Rot {}, {}).",
            self.receipt.created, self.receipt.rot_version, self.receipt.platform
        )];
        for d in &self.disks {
            v.push(format!("Disk {}", d.line()));
        }
        for p in &self.partitions {
            v.push(format!(
                "{} {} (Rot's {}, {}{}).",
                if p.delete {
                    "Delete partition"
                } else {
                    "Erase the signatures of (keep the partition entry)"
                },
                p.path,
                p.role.id(),
                human_bytes(p.size),
                p.fstype
                    .as_deref()
                    .map(|f| format!(", {f}"))
                    .unwrap_or_default()
            ));
        }
        if let Some(e) = &self.esp_files {
            v.push(format!(
                "On the shared EFI system partition {}, delete only: {} (and EFI/rot if it is then empty). Other systems' boot files stay.",
                e.check.path,
                e.paths.join(", ")
            ));
        }
        for e in &self.efi_entries {
            v.push(format!(
                "Delete the firmware boot entry Boot{} \"{}\" ({}).",
                e.number,
                e.label,
                e.path.as_deref().unwrap_or("?")
            ));
        }
        if let Some(d) = &self.bios_boot_code {
            v.push(format!(
                "Clear GRUB's boot code in the first 440 bytes of {} (the partition table stays).",
                d.path
            ));
        }
        for u in &self.unconfirmed {
            v.push(format!("Left alone (not confirmed on this machine): {u}."));
        }
        v.push("Freed space stays unallocated; grow a neighbouring partition with that system's own tools if you like.".into());
        v
    }

    /// The ordered steps.
    pub fn steps(&self) -> Vec<Step> {
        let mut v = Vec::new();
        for e in &self.efi_entries {
            v.push(Step::new(
                format!("Delete the firmware boot entry Boot{} ({})", e.number, e.label),
                "efibootmgr",
                ["--quiet", "--bootnum", e.number.as_str(), "--delete-bootnum"],
                "Only firmware boot entries were changed so far. Check them with `efibootmgr` and retry.",
            ));
        }
        if let Some(e) = &self.esp_files {
            let dev = e.check.path.as_str();
            let check = DeviceCheck::Partition(e.check.clone());
            let note = format!(
                "Some of Rot's files may remain on {dev}; nothing else was changed. `umount {ESP_MOUNT}` if it is mounted, then retry."
            );
            v.push(Step::new(
                "Create the mount point for the EFI system partition",
                "mkdir",
                ["-p", ESP_MOUNT],
                note.as_str(),
            ));
            v.push(
                Step::new(
                    format!("Mount the shared EFI system partition {dev}"),
                    "mount",
                    ["-t", "vfat", dev, ESP_MOUNT],
                    note.as_str(),
                )
                .check(check.clone()),
            );
            let mut rm = vec!["-f".to_string(), "--".into()];
            rm.extend(e.paths.iter().map(|p| format!("{ESP_MOUNT}/{p}")));
            v.push(Step::new(
                "Delete Rot's files from the EFI system partition",
                "rm",
                rm,
                note.as_str(),
            ));
            v.push(Step::new(
                "Delete EFI/rot if it is empty",
                "find",
                [
                    &format!("{ESP_MOUNT}/EFI"),
                    "-maxdepth",
                    "1",
                    "-type",
                    "d",
                    "-name",
                    "rot",
                    "-empty",
                    "-delete",
                ],
                note.as_str(),
            ));
            v.push(Step::new(
                "Unmount the EFI system partition",
                "umount",
                [ESP_MOUNT],
                note.as_str(),
            ));
        }
        for p in &self.partitions {
            v.push(
                Step::new(
                    format!("Erase the signatures on {} (Rot's {})", p.path, p.role.id()),
                    "wipefs",
                    ["--all", p.path.as_str()],
                    format!(
                        "{} may be partly erased; the other partitions are unchanged. Retry, or remove it by hand with `wipefs --all {}`.",
                        p.path, p.path
                    ),
                )
                .check(DeviceCheck::Partition(p.check.clone())),
            );
        }
        let mut disks: Vec<&DiskCheck> = Vec::new();
        for p in self.partitions.iter().filter(|p| p.delete) {
            if !disks.iter().any(|d| d.path == p.check.disk.path) {
                disks.push(&p.check.disk);
            }
        }
        for d in disks {
            let mut args = vec!["--lock".to_string(), "--delete".into(), d.path.clone()];
            args.extend(
                self.partitions
                    .iter()
                    .filter(|p| p.delete && p.check.disk.path == d.path)
                    .map(|p| p.check.partn.to_string()),
            );
            v.push(
                Step::new(
                    format!("Delete Rot's partitions from {}", d.path),
                    "sfdisk",
                    args,
                    format!(
                        "Rot's partitions on {} are erased but may still be listed; delete them with `sfdisk --delete {} <number>` or a partitioning tool.",
                        d.path, d.path
                    ),
                )
                .check(DeviceCheck::Disk(d.clone())),
            );
        }
        if !self.partitions.is_empty() {
            v.push(Step::new(
                "Wait for the partition changes to settle",
                "udevadm",
                ["settle", "--timeout=30"],
                "Harmless: the removal is complete.",
            ));
        }
        if let Some(d) = &self.bios_boot_code {
            v.push(
                Step::new(
                    format!("Clear GRUB's boot code on {}", d.path),
                    "dd",
                    [
                        "if=/dev/zero",
                        &format!("of={}", d.path),
                        "bs=440",
                        "count=1",
                        "conv=notrunc,fsync",
                    ],
                    "Rot's partitions are gone; the disk may still start GRUB's boot code, which stops with an error. Retry this step.",
                )
                // The table changed in the previous steps (same disk, same id).
                .check(DeviceCheck::Disk(d.clone().without_ptuuid())),
            );
        }
        v
    }
}

fn disk_of<'a>(snap: &'a Snapshot, partuuid: &str) -> Option<&'a Disk> {
    snap.storage.by_partuuid(partuuid).map(|(d, _)| d)
}

/// Plan the removal of the installation the receipt describes.
pub fn plan_removal(
    receipt: &Receipt,
    snap: &Snapshot,
    efi: &[EfiEntry],
) -> Result<Removal, Refusal> {
    receipt
        .validate()
        .map_err(|e| Refusal::InvalidRequest(format!("{e:#}")))?;
    if receipt.platform != snap.platform.id() {
        return Err(Refusal::Platform(format!(
            "The receipt is for {}, this machine is {}.",
            receipt.platform,
            snap.platform.id()
        )));
    }
    let owned = ownership_check(receipt, snap);
    let mut partitions = Vec::new();
    let mut esp_files = None;
    let mut disks: Vec<DiskIdentity> = Vec::new();
    let mut confirmed: Vec<String> = Vec::new();
    for r in &owned {
        let OwnedResource::Partition {
            partuuid,
            path,
            role,
            fstype,
            created_by_rot,
        } = r
        else {
            continue;
        };
        confirmed.push(partuuid.to_ascii_lowercase());
        let (disk, p) = snap
            .storage
            .by_partuuid(partuuid)
            .ok_or_else(|| Refusal::Internal(format!("{partuuid} vanished")))?;
        if snap.boot_disk.as_deref() == Some(disk.dev.kname.as_str()) {
            return Err(Refusal::BootDevice {
                device: path.clone(),
            });
        }
        if disk.dev.read_only || p.read_only {
            return Err(Refusal::ReadOnly {
                device: path.clone(),
            });
        }
        let busy = snap.storage.partition_busy(p);
        if let Some(reason) = busy
            .into_iter()
            .next()
            .or_else(|| snap.inspection.held.get(&p.path).cloned())
        {
            return Err(Refusal::InUse {
                device: path.clone(),
                reason,
            });
        }
        let check = PartCheck::of(disk, p).ok_or_else(|| Refusal::NotInspected {
            device: path.clone(),
            detail: "lsblk did not report its number, PARTUUID and start".into(),
        })?;
        if !disks.iter().any(|d| d.path == disk.dev.path) {
            disks.push(DiskIdentity::of(disk, snap));
        }
        // An ESP (or boot partition) Rot did not create is shared: only Rot's files go.
        if !created_by_rot && *role != Role::Root {
            continue;
        }
        partitions.push(PartRemoval {
            role: *role,
            partuuid: partuuid.clone(),
            path: path.clone(),
            size: p.size,
            fstype: fstype.clone(),
            delete: *created_by_rot,
            check,
        });
    }
    for r in &owned {
        if let OwnedResource::EspPaths { partuuid, paths } = r {
            let esp_deleted = partitions
                .iter()
                .any(|p| p.partuuid.eq_ignore_ascii_case(partuuid));
            if esp_deleted {
                continue;
            }
            let (disk, p) = snap
                .storage
                .by_partuuid(partuuid)
                .ok_or_else(|| Refusal::Internal(format!("{partuuid} vanished")))?;
            let check = PartCheck::of(disk, p).ok_or_else(|| Refusal::NotInspected {
                device: p.path.clone(),
                detail: "lsblk did not report its number, PARTUUID and start".into(),
            })?;
            esp_files = Some(EspFiles {
                check,
                paths: paths.clone(),
            });
        }
    }
    if partitions.is_empty() && esp_files.is_none() {
        return Err(Refusal::InvalidRequest(
            "No partition the receipt names exists on this machine with the recorded identity (disk, partition table, position, size and file system), so nothing can be removed safely.".into(),
        ));
    }
    let unconfirmed = receipt
        .partitions
        .iter()
        .filter(|rp| !confirmed.contains(&rp.partuuid.to_ascii_lowercase()))
        .map(|rp| {
            format!(
                "the {} partition with PARTUUID {} ({})",
                rp.role.id(),
                rp.partuuid,
                human_bytes(rp.size)
            )
        })
        .collect();

    // Firmware entries that start a loader on a deleted partition, or Rot's
    // directory on the shared ESP.
    let deleted: Vec<String> = partitions
        .iter()
        .filter(|p| p.delete)
        .map(|p| p.partuuid.to_ascii_lowercase())
        .collect();
    let shared_esp = esp_files
        .as_ref()
        .map(|e| e.check.partuuid.to_ascii_lowercase());
    let efi_entries = if snap.firmware == Firmware::Uefi {
        efi.iter()
            .filter(|e| match &e.partuuid {
                Some(u) if deleted.contains(u) => true,
                Some(u) if Some(u) == shared_esp.as_ref() => e
                    .path
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().starts_with("\\efi\\rot\\")),
                _ => false,
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let bios_boot_code = if snap.firmware == Firmware::Bios {
        partitions
            .iter()
            .find(|p| p.role == Role::BiosBoot && p.delete)
            .and_then(|p| disk_of(snap, &p.partuuid))
            .map(DiskCheck::of)
    } else {
        None
    };
    Ok(Removal {
        schema: REMOVAL_SCHEMA,
        receipt: receipt.clone(),
        firmware: snap.firmware,
        disks,
        partitions,
        esp_files,
        efi_entries,
        bios_boot_code,
        unconfirmed,
    })
}

/// Recompute the removal from a fresh snapshot and firmware entries; it must
/// be exactly the reviewed one.
pub fn revalidate_removal(
    reviewed: &Removal,
    confirmed_digest: &str,
    snap: &Snapshot,
    efi: &[EfiEntry],
) -> Result<(), Refusal> {
    let digest = reviewed.digest();
    if digest != confirmed_digest {
        return Err(Refusal::DigestMismatch {
            confirmed: confirmed_digest.into(),
            actual: digest,
        });
    }
    let fresh = plan_removal(&reviewed.receipt, snap, efi)?;
    if fresh.digest() != digest {
        return Err(Refusal::Changed {
            what: "The disks or firmware boot entries".into(),
            detail: "the removal plan computed now differs from the reviewed one".into(),
        });
    }
    Ok(())
}

/// Partitions that can hold a Rot root (the receipt is inside): the name
/// or file-system label Rot gives its root partition. Manual-mode roots keep
/// their own name; give their receipt explicitly.
pub fn root_candidates(snap: &Snapshot) -> Vec<&crate::lsblk::BlockDev> {
    snap.storage
        .disks
        .iter()
        .flat_map(|d| &d.parts)
        .filter(|p| {
            p.partlabel.as_deref() == Some(crate::plan::ROOT_LABEL)
                || p.label.as_deref() == Some(crate::plan::ROOT_LABEL)
        })
        .collect()
}

/// Mount options that never write (no journal replay).
fn ro_options(fstype: &str) -> &'static str {
    match fstype {
        "btrfs" => "subvol=/@",
        "ext4" | "ext3" => "noload",
        "xfs" => "norecovery",
        _ => "",
    }
}

fn read_receipt_from(device: &str, fstype: &str, cancel: &CancelToken) -> anyhow::Result<Receipt> {
    let path = crate::receipt::RECEIPT_PATH
        .trim_start_matches('/')
        .to_string();
    crate::inspect::with_mounted_ro(
        device,
        fstype,
        ro_options(fstype),
        Elevation::None,
        cancel,
        |dir| Receipt::load(&dir.join(&path)),
    )
}

/// Read the receipt from Rot's root partition `part` without writing to it:
/// an encrypted one is opened read-only with `passphrase` and closed again.
/// Needs root.
pub fn read_receipt(
    part: &crate::lsblk::BlockDev,
    passphrase: Option<&Secret>,
    cancel: &CancelToken,
) -> anyhow::Result<Receipt> {
    let fstype = part.fstype.as_deref().unwrap_or_default();
    if fstype != "crypto_LUKS" {
        return read_receipt_from(&part.path, fstype, cancel);
    }
    let Some(pass) = passphrase else {
        anyhow::bail!(
            "{} is encrypted; its passphrase is needed to read the receipt",
            part.path
        );
    };
    let name = format!("rot-receipt-{}", std::process::id());
    let cryptsetup = Cmd::tool("cryptsetup")?;
    let blkid = Cmd::tool("blkid")?;
    cryptsetup
        .clone()
        .args([
            "open",
            "--readonly",
            "--type",
            "luks",
            "--key-file=-",
            part.path.as_str(),
            name.as_str(),
        ])
        .stdin_secret(pass.clone())
        .run_checked(cancel, &format!("opening {} read-only", part.path))?;
    let mapper = format!("/dev/mapper/{name}");
    let result = blkid
        .args(["-p", "-o", "value", "-s", "TYPE", mapper.as_str()])
        .run_checked(cancel, "reading the file system type")
        .and_then(|o| read_receipt_from(&mapper, o.stdout_str().trim(), cancel));
    cryptsetup
        .args(["close", name.as_str()])
        .run_checked(&CancelToken::new(), &format!("closing {mapper}"))?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efibootmgr_output() {
        let text = "BootCurrent: 0001\nTimeout: 0 seconds\nBootOrder: 0003,0001,0000\n\
Boot0000* UiApp\tFvVol(7cb8bdc9-f8eb-4f34-aaea-3ee4af6516a1)/FvFile(462caa21-7614-4503-836e-8ab6f4662331)\n\
Boot0001* UEFI QEMU HARDDISK\tPciRoot(0x0)/Pci(0x2,0x0){auto_created_boot_option}\n\
Boot0003* Rot\tHD(1,GPT,4B1A8E39-0E6D-4C55-9D6A-9E0A61B8A3C1,0x800,0x100000)/\\EFI\\rot\\grubx64.efi\n\
Boot0004* Linux Boot Manager  HD(1,GPT,4b1a8e39-0e6d-4c55-9d6a-9e0a61b8a3c2,0x800,0x200000)/File(\\EFI\\systemd\\systemd-bootx64.efi)\n";
        let e = parse_efibootmgr(text);
        assert_eq!(e.len(), 4);
        assert_eq!(e[2].number, "0003");
        assert_eq!(e[2].label, "Rot");
        assert_eq!(
            e[2].partuuid.as_deref(),
            Some("4b1a8e39-0e6d-4c55-9d6a-9e0a61b8a3c1")
        );
        assert_eq!(e[2].path.as_deref(), Some("\\EFI\\rot\\grubx64.efi"));
        assert_eq!(e[3].label, "Linux Boot Manager");
        assert_eq!(
            e[3].path.as_deref(),
            Some("\\EFI\\systemd\\systemd-bootx64.efi")
        );
        assert_eq!(e[0].partuuid, None);
    }
}
