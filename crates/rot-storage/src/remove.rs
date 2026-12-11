use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation};
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::discover::{Firmware, Snapshot};
use crate::lsblk::Disk;
use crate::plan::{DiskIdentity, Role};
use crate::receipt::{OwnedResource, RECOVERY_DIR, Receipt, ReceiptState, ownership_check};
use crate::refusal::Refusal;
use crate::risk::{self, Risk};
use crate::steps::Step;
use crate::verify::{DeviceCheck, DiskCheck, PartCheck};
use rot_core::fmt;

pub const REMOVAL_SCHEMA: u32 = 2;

pub const ESP_MOUNT: &str = "/run/rot-remove/esp";

pub const EFI_ENTRY_PREFIX: &str = "efi-boot-entry:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfiEntry {
    pub number: String,
    pub label: String,

    pub partuuid: Option<String>,

    pub path: Option<String>,
}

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
    pub check: PartCheck,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EspFiles {
    pub check: PartCheck,

    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removal {
    pub schema: u32,
    pub receipt: Receipt,
    pub firmware: Firmware,
    pub disks: Vec<DiskIdentity>,
    pub partitions: Vec<PartRemoval>,
    pub esp_files: Option<EspFiles>,
    pub efi_entries: Vec<EfiEntry>,

    pub bios_boot_code: Option<DiskCheck>,

    pub unconfirmed: Vec<String>,

    pub kept: Vec<String>,

    pub homes: Option<Vec<String>>,

    pub risks: Vec<Risk>,
}

pub struct Installation {
    pub receipt: Receipt,
    pub homes: Option<Vec<String>>,
}

impl Removal {
    pub fn digest(&self) -> Result<String, Refusal> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| Refusal::Internal(format!("the removal plan did not serialize: {e}")))?;
        Ok(Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![format!(
            "Remove the {}Rot installation of {} (Rot {}, {}).",
            if self.receipt.state == ReceiptState::Installing {
                "interrupted "
            } else {
                ""
            },
            self.receipt.created,
            self.receipt.rot_version,
            self.receipt.platform
        )];
        for d in &self.disks {
            v.push(format!("Disk {}", d.line()));
        }
        for p in &self.partitions {
            v.push(format!(
                "Delete partition {} (Rot's {}, {}{}).",
                p.path,
                p.role.id(),
                fmt::bytes(p.size),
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
                "Delete the firmware boot entry Boot{} \"{}\" ({}); it also leaves the firmware's boot order, so the other entries keep their order from before Rot was installed.",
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
        if let Some(h) = self.home_note() {
            v.push(h);
            v.push("Other operating systems and their partitions are not touched.".into());
        }
        for u in &self.unconfirmed {
            v.push(format!("Left alone (not confirmed on this machine): {u}."));
        }
        for k in &self.kept {
            v.push(format!("Left alone: {k}."));
        }
        for r in &self.risks {
            v.push(format!("CONFIRM: {}", r.describe()));
        }
        v.push("Freed space stays unallocated; grow a neighbouring partition with that system's own tools if you like.".into());
        v
    }

    pub fn confirm_word(&self) -> String {
        risk::phrase(&self.risks).unwrap_or_else(|| "remove".into())
    }

    pub fn home_note(&self) -> Option<String> {
        if !self.partitions.iter().any(|p| p.role == Role::Root) {
            return None;
        }
        Some(match &self.homes {
            Some(h) if h.is_empty() => "Rot's root partition holds no personal files in /home.".to_string(),
            Some(h) => format!(
                "Erased with Rot's root partition, including every file in them: {}. Copy what you want to keep first.",
                h.join(", ")
            ),
            None => "Everything inside Rot's root partition goes with it, including /home (the receipt was given as a file, so its home directories were not listed). Copy what you want to keep first.".to_string(),
        })
    }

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
            let (dirs, files): (Vec<&String>, Vec<&String>) =
                e.paths.iter().partition(|p| p.as_str() == RECOVERY_DIR);
            for (flag, paths, label) in [
                (
                    "-f",
                    files,
                    "Delete Rot's files from the EFI system partition",
                ),
                (
                    "-rf",
                    dirs,
                    "Delete Rot's known-good kernel copies from the EFI system partition",
                ),
            ] {
                if paths.is_empty() {
                    continue;
                }
                let mut rm = vec![flag.to_string(), "--".into()];
                rm.extend(paths.iter().map(|p| format!("{ESP_MOUNT}/{p}")));
                v.push(Step::new(label, "rm", rm, note.as_str()));
            }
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
                "Delete the loader directory if it is empty",
                "find",
                [
                    ESP_MOUNT,
                    "-maxdepth",
                    "1",
                    "-type",
                    "d",
                    "-name",
                    "loader",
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
        for p in &self.partitions {
            if !disks.iter().any(|d| d.path == p.check.disk.path) {
                disks.push(&p.check.disk);
            }
        }
        for d in disks {
            let mut args = vec!["--lock".to_string(), "--delete".into(), d.path.clone()];
            args.extend(
                self.partitions
                    .iter()
                    .filter(|p| p.check.disk.path == d.path)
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

                .check(DeviceCheck::Disk(d.clone().without_ptuuid())),
            );
        }
        v
    }
}

fn disk_of<'a>(snap: &'a Snapshot, partuuid: &str) -> Option<&'a Disk> {
    snap.storage.by_partuuid(partuuid).map(|(d, _)| d)
}

pub fn plan_removal(
    receipt: &Receipt,
    homes: Option<&[String]>,
    snap: &Snapshot,
    efi: &[EfiEntry],
    accept: &[Risk],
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
    let mut kept = Vec::new();
    let mut found = Vec::new();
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

        if !created_by_rot {
            if *role == Role::Root {
                kept.push(format!(
                    "the root partition {path}, which was prepared before the installation: Rot's system stays in it, so delete its contents with the tools you prepared it with"
                ));
            }
            continue;
        }
        if *role == Role::Esp {
            match snap.inspection.esps.get(&p.path) {
                Some(Ok(info)) => {
                    let systems = info.systems();
                    if !systems.is_empty() {
                        found.push(Risk::OtherBootLoaders {
                            esp: p.path.clone(),
                            systems,
                        });
                    }
                }
                Some(Err(e)) => {
                    return Err(Refusal::NotInspected {
                        device: p.path.clone(),
                        detail: e.clone(),
                    });
                }
                None => {
                    return Err(Refusal::NotInspected {
                        device: p.path.clone(),
                        detail: "its contents are unknown, so it may start other systems; the uninstaller needs root privileges to read it".into(),
                    });
                }
            }
        }
        partitions.push(PartRemoval {
            role: *role,
            partuuid: partuuid.clone(),
            path: path.clone(),
            size: p.size,
            fstype: fstype.clone(),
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
    if let Some(rp) = receipt.partitions.iter().find(|rp| {
        !confirmed.contains(&rp.partuuid.to_ascii_lowercase())
            && !snap.storage.partuuid_devices(&rp.partuuid).is_empty()
    }) {
        return Err(Refusal::InvalidRequest(format!(
            "The {} partition with PARTUUID {} exists, but its disk, partition table, position, size or file system differ from the receipt, so the receipt no longer describes this machine. Nothing is removed.",
            rp.role.id(),
            rp.partuuid
        )));
    }
    if partitions.is_empty() && esp_files.is_none() {
        return Err(Refusal::InvalidRequest(
            "No partition the receipt names exists on this machine with the recorded identity (disk, partition table, position, size and file system), so nothing can be removed safely.".into(),
        ));
    }
    let mut unconfirmed: Vec<String> = receipt
        .partitions
        .iter()
        .filter(|rp| !confirmed.contains(&rp.partuuid.to_ascii_lowercase()))
        .map(|rp| {
            format!(
                "the {} partition with PARTUUID {} ({})",
                rp.role.id(),
                rp.partuuid,
                fmt::bytes(rp.size)
            )
        })
        .collect();

    let deleted: Vec<String> = partitions
        .iter()
        .map(|p| p.partuuid.to_ascii_lowercase())
        .collect();
    let rot_esp = receipt
        .esp
        .as_ref()
        .map(|e| e.partuuid.to_ascii_lowercase());
    let labels: Vec<&str> = receipt
        .boot_entries
        .iter()
        .filter_map(|e| e.strip_prefix(EFI_ENTRY_PREFIX))
        .collect();
    let efi_entries: Vec<EfiEntry> = if snap.firmware == Firmware::Uefi {
        efi.iter()
            .filter(|e| {
                let rot_loader = e
                    .path
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().starts_with("\\efi\\rot\\"));
                let on_rot_esp = e.partuuid.is_some() && e.partuuid == rot_esp;
                let deleted_target = e.partuuid.as_ref().is_some_and(|u| deleted.contains(u));
                deleted_target
                    || (rot_loader && on_rot_esp)
                    || (rot_loader && e.partuuid.is_none() && labels.contains(&e.label.as_str()))
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    for label in labels {
        if efi_entries.iter().any(|e| e.label == label) {
            continue;
        }
        unconfirmed.push(if snap.firmware == Firmware::Uefi {
            format!(
                "the firmware boot entry \"{label}\": this computer's firmware does not list it (it was made on another computer, or the firmware reset its entries)"
            )
        } else {
            format!(
                "the firmware boot entry \"{label}\": this system was not started through UEFI, so the firmware's entries cannot be read; start the installation medium through UEFI to remove it"
            )
        });
    }
    let bios_boot_code = if snap.firmware == Firmware::Bios {
        partitions
            .iter()
            .find(|p| p.role == Role::BiosBoot)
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
        kept,
        homes: homes.map(<[String]>::to_vec),
        risks: risk::missing(found, accept).map_err(|risks| Refusal::Unaccepted { risks })?,
    })
}

pub fn revalidate_removal(
    reviewed: &Removal,
    confirmed_digest: &str,
    snap: &Snapshot,
    efi: &[EfiEntry],
) -> Result<(), Refusal> {
    let digest = reviewed.digest()?;
    if digest != confirmed_digest {
        return Err(Refusal::DigestMismatch {
            confirmed: confirmed_digest.into(),
            actual: digest,
        });
    }
    let fresh = plan_removal(
        &reviewed.receipt,
        reviewed.homes.as_deref(),
        snap,
        efi,
        &reviewed.risks,
    )?;
    if fresh.digest()? != digest {
        return Err(Refusal::Changed {
            what: "The disks or firmware boot entries".into(),
            detail: "the removal plan computed now differs from the reviewed one".into(),
        });
    }
    Ok(())
}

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

fn homes_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| {
                    std::fs::read_dir(e.path()).is_ok_and(|mut inner| inner.next().is_some())
                })
                .map(|e| format!("/home/{}", e.file_name().to_string_lossy()))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn read_installation_from(
    device: &str,
    fstype: &str,
    cancel: &CancelToken,
) -> anyhow::Result<Installation> {
    let receipt = crate::receipt::RECEIPT_PATH.trim_start_matches('/');
    crate::inspect::with_mounted_ro(
        device,
        fstype,
        crate::inspect::ro_options(fstype),
        Elevation::None,
        cancel,
        |dir| {
            let (root, home) = if fstype == "btrfs" {
                let own = dir.join(crate::plan::HOME_SUBVOL);
                let root = dir.join(crate::snapshot::ROOT_SUBVOL);
                let home = if own.is_dir() { own } else { root.join("home") };
                (root, home)
            } else {
                (dir.to_path_buf(), dir.join("home"))
            };
            Ok(Installation {
                receipt: Receipt::load(&root.join(receipt))?,
                homes: Some(homes_in(&home)),
            })
        },
    )
}

pub fn read_installation(
    part: &crate::lsblk::BlockDev,
    passphrase: Option<&Secret>,
    cancel: &CancelToken,
) -> anyhow::Result<Installation> {
    let fstype = part.fstype.as_deref().unwrap_or_default();
    if fstype != "crypto_LUKS" {
        return read_installation_from(&part.path, fstype, cancel);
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
        .and_then(|o| read_installation_from(&mapper, o.stdout_str().trim(), cancel));
    cryptsetup
        .args(["close", name.as_str()])
        .run_checked(&CancelToken::new(), &format!("closing {mapper}"))?;
    result
}
