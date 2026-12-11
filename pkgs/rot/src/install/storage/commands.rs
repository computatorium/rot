use anyhow::{Context, Result, bail};

use super::{
    ALONGSIDE_RECORD, ESP_LABEL, MAPPER, MNT, NewPart, Plan, ROOT_LABEL, Resize, SUDO, XBOOT_LABEL,
    partition_busy,
};
use crate::common::cancel::CancelToken;
use crate::common::process::Cmd;
use crate::common::units::exact_bytes;
use crate::install::probe::inspect::{self, Loader, ShrinkFs};
use crate::install::probe::storage as lsb;

pub fn operations(plan: &Plan) -> Vec<String> {
    let mut ops = Vec::new();
    if let Some(r) = &plan.resize {
        ops.push(format!(
            "Check the {} file system on {} and shrink it to {}, then end partition {} at sector {} (it starts at sector {} as before; type, PARTUUID, name and attributes are kept). Its files are not changed.{}",
            r.fs.name(),
            r.part,
            exact_bytes(r.new_size),
            r.partn,
            r.new_end,
            r.start,
            if r.fs == ShrinkFs::Ntfs {
                " Windows checks the file system once at its next start."
            } else {
                ""
            }
        ));
    }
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
    if let Some(x) = &plan.xboot {
        ops.push(format!(
            "Format the new boot partition as FAT32, label {XBOOT_LABEL}, UUID {}.",
            x.fs_uuid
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
    let mounts: Vec<String> = plan
        .mounts()
        .iter()
        .map(|(d, t, _)| format!("{d} at {t}"))
        .collect();
    ops.push(format!("Mount {}.", mounts.join(", ")));
    if plan.xboot.is_some() {
        ops.push("Install systemd-boot on the shared EFI system partition (also as its fallback loader EFI/BOOT/BOOTX64.EFI) and make it the first firmware boot entry; Rot's kernels go on the new boot partition.".to_string());
        if !plan.others.is_empty() {
            ops.push(format!(
                "Keep {} in the boot menu.",
                plan.others.join(" and ")
            ));
        }
        for l in &plan.chainload {
            ops.push(format!(
                "Add a boot menu entry for {} that starts /EFI/{}/{}.",
                l.title, l.dir, l.efi
            ));
        }
    }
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
        if let Some(r) = &plan.resize {
            let n = r.partn;
            c = c
                .arg(format!("--delete={n}"))
                .arg(format!("--new={n}:{}:{}", r.start, r.new_end))
                .arg(format!("--typecode={n}:{}", r.parttype))
                .arg(format!("--partition-guid={n}:{}", r.partuuid));
            if let Some(name) = &r.name {
                c = c.arg(format!("--change-name={n}:{name}"));
            }
            if let Some(f) = &r.flags {
                c = c.arg(format!("--attributes={n}:=:{f}"));
            }
        }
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

pub fn mkfs_vfat_cmd(device: &str, label: &str, volid: &str) -> Result<Cmd> {
    Ok(Cmd::tool("mkfs.vfat")?
        .args(["-F", "32", "-n", label, "-i", volid])
        .arg(device)
        .elevate(SUDO))
}

/// Commands that shrink a file system to `r.new_size`, in order; the first ones only check.
/// ntfsresize asks for confirmation on standard input, given by the caller.
pub fn shrink_cmds(r: &Resize) -> Result<Vec<(Cmd, bool)>> {
    Ok(match r.fs {
        ShrinkFs::Ntfs => vec![
            (
                Cmd::tool("ntfs-3g.probe")?
                    .args(["--readwrite", r.part.as_str()])
                    .elevate(SUDO),
                false,
            ),
            (
                Cmd::tool("ntfsresize")?
                    .args(["--no-action", "--no-progress-bar", "--size"])
                    .arg(r.new_size.to_string())
                    .arg(&r.part)
                    .elevate(SUDO),
                false,
            ),
            (
                Cmd::tool("ntfsresize")?
                    .args(["--no-progress-bar", "--size"])
                    .arg(r.new_size.to_string())
                    .arg(&r.part)
                    .elevate(SUDO),
                true,
            ),
        ],
        ShrinkFs::Ext4 => vec![
            (
                Cmd::tool("e2fsck")?
                    .args(["-f", "-p", r.part.as_str()])
                    .elevate(SUDO),
                false,
            ),
            (
                Cmd::tool("resize2fs")?
                    .arg(&r.part)
                    .arg(format!("{}K", r.new_size / 1024))
                    .elevate(SUDO),
                false,
            ),
        ],
    })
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

/// Writes the partition Rot shrank and the partitions it created to [`ALONGSIDE_RECORD`].
pub fn alongside_record_cmd(plan: &Plan) -> Result<Option<Cmd>> {
    if plan.xboot.is_none() {
        return Ok(None);
    }
    let shrunk = plan.resize.as_ref().map(|r| {
        serde_json::json!({
            "partuuid": r.partuuid,
            "fs": r.fs.id(),
            "original_size_bytes": r.size,
        })
    });
    let created: Vec<&str> = plan.new_parts.iter().map(|p| p.partuuid.as_str()).collect();
    let mut text = serde_json::json!({ "shrunk": shrunk, "created": created }).to_string();
    text.push('\n');
    Ok(Some(
        Cmd::tool("install")?
            .args(["-D", "-m", "0644", "/dev/stdin", ALONGSIDE_RECORD])
            .stdin_bytes(text.into_bytes())
            .elevate(SUDO),
    ))
}

/// (mount point, commands that mount it). A shared ESP the running system has mounted is
/// mounted again; the kernel shares its file system between both mounts.
pub fn mount_cmds(plan: &Plan) -> Result<Vec<(&'static str, Vec<Cmd>)>> {
    let mut out = Vec::new();
    for (device, target, opts) in plan.mounts() {
        let mut cmds = Vec::new();
        if target != MNT {
            cmds.push(
                Cmd::tool("install")?
                    .args(["-d", "-m", "0755", target])
                    .elevate(SUDO),
            );
        }
        let mut m = Cmd::tool("mount")?;
        if !opts.is_empty() {
            m = m.args(["-o", opts]);
        }
        cmds.push(m.arg(device).arg(target).elevate(SUDO));
        out.push((target, cmds));
    }
    Ok(out)
}

pub fn review_commands(plan: &Plan) -> Result<Vec<String>> {
    let mut v: Vec<String> = Vec::new();
    if let Some(r) = &plan.resize {
        for (c, confirm) in shrink_cmds(r)? {
            v.push(if confirm {
                format!("{}   (answers y on standard input)", c.display())
            } else {
                c.display()
            });
        }
    }
    v.extend(partition_cmds(plan)?.iter().map(Cmd::display));
    if let Some(x) = &plan.xboot {
        v.push(mkfs_vfat_cmd(&x.device, XBOOT_LABEL, &x.volid)?.display());
    }
    if let Some(volid) = &plan.esp.format_volid {
        v.push(wipe_cmd(&plan.esp.device)?.display());
        v.push(mkfs_vfat_cmd(&plan.esp.device, ESP_LABEL, volid)?.display());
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
    for (_, cmds) in mount_cmds(plan)? {
        v.extend(cmds.iter().map(Cmd::display));
    }
    if let Some(c) = alongside_record_cmd(plan)? {
        v.push(format!("{}   (record on standard input)", c.display()));
    }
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
    let mut check = vec![&plan.root.device];
    if plan.xboot.is_none() {
        check.push(&plan.esp.device);
    }
    if let Some(r) = &plan.resize {
        check.push(&r.part);
        let (_, p) = storage
            .partition(&r.part)
            .with_context(|| format!("{} is no longer present. Nothing was written.", r.part))?;
        if inspect::held(&r.part) {
            bail!("{} is now in use. Nothing was written.", r.part);
        }
        if p.partuuid.as_deref() != Some(r.partuuid.as_str())
            || p.sector_range(id_log_sec(plan)) != Some((r.start, r.end))
        {
            bail!("{} changed since the review. Nothing was written.", r.part);
        }
    }
    for path in check {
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

fn id_log_sec(plan: &Plan) -> u64 {
    plan.disks.first().map(|d| d.log_sec).unwrap_or(512)
}

/// File name of the boot menu entry that starts another system's boot loader.
pub fn chainload_entry_name(l: &Loader) -> String {
    let id: String = l
        .dir
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("rot-chainload-{id}.conf")
}

/// A Boot Loader Specification entry on the ESP; its `efi` path is relative to the ESP.
pub fn chainload_entry(l: &Loader) -> String {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    format!(
        "title {}\nefi /EFI/{}/{}\nsort-key z-{}\n",
        clean(&l.title),
        clean(&l.dir),
        clean(&l.efi),
        chainload_entry_name(l)
            .trim_start_matches("rot-chainload-")
            .trim_end_matches(".conf")
    )
}
