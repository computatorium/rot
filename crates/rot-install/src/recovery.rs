use std::path::Path;

use anyhow::{Context, Result, bail};
use rot_core::boot::{ENTRIES, KernelImage};
use rot_storage::receipt::RECOVERY_DIR;
use rot_storage::snapshot::{self, Entry, Facts, SNAPSHOTS_SUBVOL};
use rot_storage::{Step, write_file_step};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::process::{Cmd, Elevation};

use crate::secure::{self, KERNEL_CMDLINE, UKI_CONF};

pub const RESCUE_ENTRY: &str = "rot-rescue.conf";
pub const KNOWN_GOOD_ENTRY: &str = "rot-known-good.conf";
pub const KNOWN_GOOD_KEY: &str = "rot";
pub const KNOWN_GOOD_VALUE: &str = "known-good";
pub const BOOT_KEY: &str = "boot";
pub const RESCUE_TARGET: &str = "systemd.unit=rescue.target";
pub const SULOGIN_DROPINS: [&str; 2] = [
    "/etc/systemd/system/rescue.service.d/rot-sulogin.conf",
    "/etc/systemd/system/emergency.service.d/rot-sulogin.conf",
];
pub const SULOGIN_DROPIN: &str = "[Service]\nEnvironment=SYSTEMD_SULOGIN_FORCE=1\n";
const COPY_PREFIX: &str = "@rot-known-good-";
const WORK_DIR: &str = "/run/rot-known-good";
const QUIET: [&str; 2] = ["quiet", "splash"];
const ROOT_FLAGS: &str = "rootflags=subvol=@";
const SPACE_MARGIN: u64 = 32 << 20;

pub fn known_good_dir() -> String {
    format!("/boot/{RECOVERY_DIR}")
}

fn entry_path(name: &str) -> String {
    format!("{ENTRIES}/{name}")
}

pub fn rescue_cmdline(cmdline: &str) -> String {
    let mut v: Vec<&str> = cmdline
        .split_whitespace()
        .filter(|w| !QUIET.contains(w))
        .collect();
    v.push(RESCUE_TARGET);
    v.join(" ")
}

pub fn rescue_entry(kernel: &KernelImage, cmdline: &str) -> String {
    kernel.loader_entry(
        &format!("Rot rescue mode ({})", kernel.package),
        "",
        false,
        &rescue_cmdline(cmdline),
    )
}

fn tpm_enrolled(device: &str) -> Option<bool> {
    let out = Cmd::tool("cryptsetup")
        .ok()?
        .args(["luksDump", "--", device])
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())
        .ok()?;
    out.success()
        .then(|| out.stdout_str().contains("systemd-tpm2"))
}

pub fn rescue_safe() -> bool {
    fsutil::read_capped(Path::new(KERNEL_CMDLINE), 64 << 10)
        .ok()
        .and_then(|c| secure::luks_device(&c))
        .and_then(|d| tpm_enrolled(&d))
        == Some(false)
}

pub fn rescue_withdrawal() -> Option<Step> {
    let present: Vec<String> = std::iter::once(entry_path(RESCUE_ENTRY))
        .chain(SULOGIN_DROPINS.iter().map(|d| d.to_string()))
        .filter(|p| Path::new(p).exists())
        .collect();
    if present.is_empty() {
        return None;
    }
    let mut args = vec!["-f".to_string(), "--".into()];
    args.extend(present);
    Some(Step::new(
        "Withdraw Rot's rescue mode entry and its password-free root shell",
        "rm",
        args,
        "Rescue mode is still offered; delete the files named above by hand.",
    ))
}

fn copy_name(number: u32) -> String {
    format!("{COPY_PREFIX}{number}")
}

pub fn snapshot_cmdline(cmdline: &str, number: u32) -> Option<String> {
    let words: Vec<&str> = cmdline.split_whitespace().collect();
    if !words.contains(&ROOT_FLAGS) {
        return None;
    }
    let mut v: Vec<String> = words
        .iter()
        .map(|w| {
            if *w == ROOT_FLAGS {
                format!("rootflags=subvol={}", copy_name(number))
            } else {
                (*w).to_string()
            }
        })
        .collect();
    v.push(format!("{}={number}", snapshot::BOOTED_ARG));
    Some(v.join(" "))
}

fn dir_of(number: u32) -> String {
    format!("{}/known-good-{number}", known_good_dir())
}

pub fn known_good_entry(kernel: &KernelImage, cmdline: &str, snap: &Entry) -> Option<String> {
    let options = snapshot_cmdline(cmdline, snap.number)?;
    Some(kernel.loader_entry(
        &format!(
            "Rot, last known-good state ({}, snapshot {})",
            snap.date, snap.number
        ),
        &format!("/{RECOVERY_DIR}/known-good-{}", snap.number),
        false,
        &options,
    ))
}

pub fn known_good_number() -> Option<u32> {
    let text = fsutil::read_capped(Path::new(&entry_path(KNOWN_GOOD_ENTRY)), 1 << 16).ok()?;
    snapshot::booted_snapshot(&text)
}

pub fn is_known_good(e: &Entry) -> bool {
    userdata(e, KNOWN_GOOD_KEY) == Some(KNOWN_GOOD_VALUE)
}

fn userdata<'a>(e: &'a Entry, key: &str) -> Option<&'a str> {
    e.userdata
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn copies(device: &str) -> Result<Vec<String>> {
    rot_storage::inspect::with_mounted_ro(
        device,
        "btrfs",
        "subvolid=5",
        Elevation::None,
        &CancelToken::new(),
        |top| {
            let mut v: Vec<String> = std::fs::read_dir(top)
                .with_context(|| format!("reading the btrfs top level of {device}"))?
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|n| n.starts_with(COPY_PREFIX))
                .collect();
            v.sort();
            Ok(v)
        },
    )
}

fn systemctl(args: &[&str]) -> String {
    Cmd::tool("systemctl")
        .ok()
        .and_then(|c| {
            c.args(args)
                .env("LC_ALL", "C")
                .capture(&CancelToken::new())
                .ok()
        })
        .map(|f| f.stdout_str().trim().to_string())
        .unwrap_or_default()
}

fn top_steps(device: &str, inner: Vec<Step>, note: &str) -> Vec<Step> {
    let top = format!("{WORK_DIR}/top");
    let mut v = vec![
        Step::new(
            "Create the work directory",
            "mkdir",
            ["-p", top.as_str()],
            note,
        ),
        Step::new(
            format!("Mount the btrfs top level of {device}"),
            "mount",
            ["-t", "btrfs", "-o", "subvolid=5", device, top.as_str()],
            note,
        ),
    ];
    v.extend(inner);
    v.push(Step::new(
        "Unmount the btrfs top level",
        "umount",
        [top.as_str()],
        format!("Harmless: `umount {top}` later."),
    ));
    v
}

fn delete_copies(names: &[String], note: &str) -> Option<Step> {
    if names.is_empty() {
        return None;
    }
    let mut args = vec!["subvolume".to_string(), "delete".into(), "--".into()];
    args.extend(names.iter().map(|n| format!("{WORK_DIR}/top/{n}")));
    Some(Step::new(
        "Delete the previous writable known-good copies",
        "btrfs",
        args,
        note,
    ))
}

fn snapper_delete(numbers: &[u32], label: &str, note: &str) -> Option<Step> {
    if numbers.is_empty() {
        return None;
    }
    let mut args = vec![
        "-c".to_string(),
        rot_core::snapshot::DEFAULT_CONFIG.into(),
        "delete".into(),
    ];
    args.extend(numbers.iter().map(u32::to_string));
    Some(Step::new(label, "snapper", args, note))
}

pub struct Machine {
    pub facts: Facts,
    pub boot_id: String,
    pub cmdline: Option<String>,
    pub running: Option<KernelImage>,
    pub kernel_current: bool,
    pub unified: bool,
    pub systemd_boot: bool,
    pub boot_free: u64,
    pub image_bytes: u64,
    pub system_state: String,
    pub default_active: bool,
    pub copies: Result<Vec<String>, String>,
}

impl Machine {
    pub fn read() -> Result<Machine> {
        let facts = Facts::running()?;
        let boot_id =
            fsutil::read_attr("/proc/sys/kernel/random/boot_id").context("reading the boot id")?;
        let release = fsutil::read_attr("/proc/sys/kernel/osrelease")
            .context("reading the kernel release")?;
        let modules = Path::new("/usr/lib/modules").join(&release);
        let running =
            fsutil::read_attr(modules.join("pkgbase")).and_then(|p| KernelImage::for_package(&p));
        let same = |a: &Path, b: &Path| -> bool {
            let read = |p: &Path| fsutil::read_bytes_capped(p, 256 << 20).ok();
            matches!((read(a), read(b)), (Some(x), Some(y)) if x == y)
        };
        let (kernel_current, image_bytes) = match &running {
            Some(k) => {
                let image = Path::new("/boot").join(&k.image);
                let initrd = Path::new("/boot").join(k.initrd(false));
                let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                (
                    initrd.is_file() && same(&image, &modules.join("vmlinuz")),
                    size(&image) + size(&initrd),
                )
            }
            None => (false, 0),
        };
        let default = systemctl(&["get-default"]);
        let default_active =
            !default.is_empty() && systemctl(&["is-active", "--", default.as_str()]) == "active";
        let copies = if facts.booted.is_some() {
            Ok(Vec::new())
        } else {
            copies(&facts.device).map_err(|e| format!("{e:#}"))
        };
        Ok(Machine {
            boot_id,
            cmdline: fsutil::read_attr(KERNEL_CMDLINE),
            running,
            kernel_current,
            unified: Path::new(UKI_CONF).exists(),
            systemd_boot: Path::new(ENTRIES).is_dir(),
            boot_free: fsutil::free_bytes(Path::new("/boot")).unwrap_or(0),
            image_bytes,
            system_state: systemctl(&["is-system-running"]),
            default_active,
            copies,
            facts,
        })
    }

    fn current(&self) -> Option<&Entry> {
        let n = known_good_number()?;
        self.facts.snapshots.iter().find(|s| s.number == n)
    }

    pub fn marked(&self) -> bool {
        self.current()
            .is_some_and(|e| userdata(e, BOOT_KEY) == Some(self.boot_id.as_str()))
    }

    pub fn skip_reason(&self) -> Option<String> {
        if self.facts.booted.is_some() {
            return Some("this system runs from a snapshot; only a normal boot is marked".into());
        }
        if self.system_state != "running" {
            return Some(format!(
                "systemd reports the system as {:?}, not \"running\" (a unit failed or the start has not finished), so this boot is no proof of a good state",
                self.system_state
            ));
        }
        if !self.default_active {
            return Some(
                "the default target is not active, so this boot is no proof of a good state".into(),
            );
        }
        if self.unified {
            return Some("Secure Boot signs the kernel command line, so a boot entry for a snapshot cannot be added".into());
        }
        if !self.systemd_boot {
            return Some(format!(
                "{ENTRIES} does not exist; the known-good entry needs systemd-boot"
            ));
        }
        let Some(cmdline) = &self.cmdline else {
            return Some(format!("{KERNEL_CMDLINE} is missing"));
        };
        if snapshot_cmdline(cmdline, 0).is_none() {
            return Some(format!(
                "{KERNEL_CMDLINE} does not mount the root subvolume with {ROOT_FLAGS}"
            ));
        }
        if self.running.is_none() || !self.kernel_current {
            return Some("the kernel in /boot is not the one running now (it was updated since this boot); the next boot is marked instead".into());
        }
        if self.marked() {
            return Some("this boot is already the last known-good state".into());
        }
        if let Err(e) = &self.copies {
            return Some(e.clone());
        }
        if self.boot_free < self.image_bytes + SPACE_MARGIN {
            return Some(format!(
                "/boot has {} free; a copy of the kernel and initramfs needs {}",
                rot_core::fmt::bytes(self.boot_free),
                rot_core::fmt::bytes(self.image_bytes + SPACE_MARGIN)
            ));
        }
        None
    }

    pub fn userdata(&self) -> String {
        format!(
            "{KNOWN_GOOD_KEY}={KNOWN_GOOD_VALUE},{BOOT_KEY}={}",
            self.boot_id
        )
    }

    pub fn steps(&self, snap: &Entry) -> Result<Vec<Step>> {
        let (Some(k), Some(cmdline), Ok(copies)) = (&self.running, &self.cmdline, &self.copies)
        else {
            bail!("the running kernel, {KERNEL_CMDLINE} or the btrfs top level is unknown");
        };
        let Some(entry) = known_good_entry(k, cmdline, snap) else {
            bail!("{KERNEL_CMDLINE} does not mount the root subvolume with {ROOT_FLAGS}");
        };
        let n = snap.number;
        let dir = dir_of(n);
        let copy = copy_name(n);
        let keep = "The previous known-good entry still works; the next good boot tries again.";
        let tidy =
            "Harmless: the new known-good entry is in place; the next mark removes the rest.";
        let top = format!("{WORK_DIR}/top");
        let mut inner = vec![Step::new(
            format!("Make a writable copy of snapshot {n} to boot"),
            "btrfs",
            [
                "subvolume",
                "snapshot",
                "--",
                &format!("{top}/{SNAPSHOTS_SUBVOL}/{n}/snapshot"),
                &format!("{top}/{copy}"),
            ],
            keep,
        )];
        for file in [k.image.clone(), k.initrd(false)] {
            inner.push(Step::new(
                format!("Copy /boot/{file} for the known-good entry"),
                "install",
                [
                    "-D",
                    "-m",
                    "0644",
                    &format!("/boot/{file}"),
                    &format!("{dir}/{file}"),
                ],
                keep,
            ));
        }
        let path = entry_path(KNOWN_GOOD_ENTRY);
        let next = format!("{path}.new");
        inner.push(write_file_step(&next, &entry, 0o644));
        inner.push(Step::new(
            "Switch the known-good boot entry",
            "mv",
            ["-f", "--", next.as_str(), path.as_str()],
            keep,
        ));
        let stale: Vec<String> = std::fs::read_dir(known_good_dir())
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .filter(|p| *p != dir)
                    .collect()
            })
            .unwrap_or_default();
        if !stale.is_empty() {
            let mut args = vec!["-rf".to_string(), "--".into()];
            args.extend(stale);
            inner.push(Step::new(
                "Delete the previous known-good kernel copies",
                "rm",
                args,
                tidy,
            ));
        }
        let old: Vec<String> = copies.iter().filter(|c| **c != copy).cloned().collect();
        inner.extend(delete_copies(&old, tidy));
        let mut v = top_steps(&self.facts.device, inner, keep);
        let numbers: Vec<u32> = self
            .facts
            .snapshots
            .iter()
            .filter(|e| is_known_good(e) && e.number != n)
            .map(|e| e.number)
            .collect();
        v.extend(snapper_delete(
            &numbers,
            "Delete the previous known-good snapshots",
            tidy,
        ));
        Ok(v)
    }
}

pub fn removal_steps() -> Vec<Step> {
    let mut v: Vec<Step> = rescue_withdrawal().into_iter().collect();
    v.extend(known_good_removal());
    v
}

pub fn known_good_removal() -> Vec<Step> {
    let leftover = "Only Rot's recovery files are left; delete them by hand.";
    let mut v = Vec::new();
    let present: Vec<String> = [entry_path(KNOWN_GOOD_ENTRY), known_good_dir()]
        .into_iter()
        .filter(|p| Path::new(p).exists())
        .collect();
    if !present.is_empty() {
        let mut args = vec!["-rf".to_string(), "--".into()];
        args.extend(present);
        v.push(Step::new(
            "Delete the known-good boot entry and its kernel copies",
            "rm",
            args,
            leftover,
        ));
    }
    let Ok(facts) = Facts::running() else {
        return v;
    };
    if facts.booted.is_none()
        && let Ok(names) = copies(&facts.device)
        && let Some(step) = delete_copies(&names, leftover)
    {
        v.extend(top_steps(&facts.device, vec![step], leftover));
    }
    let numbers: Vec<u32> = facts
        .snapshots
        .iter()
        .filter(|e| is_known_good(e))
        .map(|e| e.number)
        .collect();
    v.extend(snapper_delete(
        &numbers,
        "Delete the known-good snapshots",
        leftover,
    ));
    v
}
