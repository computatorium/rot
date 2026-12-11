use std::path::Path;

use anyhow::{Context, Result, bail};
use rot_storage::snapshot::{self, Entry, Facts, SNAPSHOTS_SUBVOL};
use rot_storage::{Step, write_file_step};
use rot_sys::fsutil;

use crate::files::Kernel;
use crate::secure::UKI_CONF;

pub const ENTRIES: &str = "/boot/loader/entries";
pub const RESCUE_ENTRY: &str = "rot-rescue.conf";
pub const KNOWN_GOOD_ENTRY: &str = "rot-known-good.conf";
pub const KNOWN_GOOD_DIR: &str = "/boot/rot";
pub const KNOWN_GOOD_KEY: &str = "rot";
pub const KNOWN_GOOD_VALUE: &str = "known-good";
pub const BOOT_KEY: &str = "boot";
pub const RESCUE_ARGS: &str = "systemd.unit=rescue.target systemd.setenv=SYSTEMD_SULOGIN_FORCE=1";
const QUIET: [&str; 2] = ["quiet", "splash"];
const ROOT_FLAGS: &str = "rootflags=subvol=@";
const SPACE_MARGIN: u64 = 32 << 20;

pub fn rescue_cmdline(cmdline: &str) -> String {
    let mut v: Vec<&str> = cmdline
        .split_whitespace()
        .filter(|w| !QUIET.contains(w))
        .collect();
    v.push(RESCUE_ARGS);
    v.join(" ")
}

pub fn rescue_entry(kernel: &Kernel, cmdline: &str) -> String {
    format!(
        "title   Rot rescue mode ({})\nlinux   /{}\ninitrd  /{}.img\noptions {}\n",
        kernel.package,
        kernel.image,
        kernel.initramfs,
        rescue_cmdline(cmdline)
    )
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
                format!("rootflags=subvol={SNAPSHOTS_SUBVOL}/{number}/snapshot")
            } else {
                (*w).to_string()
            }
        })
        .collect();
    v.push("systemd.volatile=overlay".into());
    v.push(format!("{}={number}", snapshot::BOOTED_ARG));
    Some(v.join(" "))
}

fn dir_of(number: u32) -> String {
    format!("{KNOWN_GOOD_DIR}/known-good-{number}")
}

pub fn known_good_entry(kernel: &Kernel, cmdline: &str, snap: &Entry) -> Option<String> {
    let options = snapshot_cmdline(cmdline, snap.number)?;
    let rel = dir_of(snap.number);
    let rel = rel.strip_prefix("/boot").unwrap_or(&rel);
    Some(format!(
        "title   Rot, last known-good state ({}, snapshot {})\nlinux   {rel}/{}\ninitrd  {rel}/{}.img\noptions {options}\n",
        snap.date, snap.number, kernel.image, kernel.initramfs
    ))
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

pub struct Machine {
    pub facts: Facts,
    pub boot_id: String,
    pub cmdline: Option<String>,
    pub running: Option<Kernel>,
    pub kernel_current: bool,
    pub unified: bool,
    pub systemd_boot: bool,
    pub boot_free: u64,
    pub image_bytes: u64,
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
            fsutil::read_attr(modules.join("pkgbase")).and_then(|p| Kernel::for_package(&p));
        let same = |a: &Path, b: &Path| -> bool {
            let read = |p: &Path| fsutil::read_bytes_capped(p, 256 << 20).ok();
            matches!((read(a), read(b)), (Some(x), Some(y)) if x == y)
        };
        let (kernel_current, image_bytes) = match &running {
            Some(k) => {
                let image = Path::new("/boot").join(&k.image);
                let initrd = Path::new("/boot").join(format!("{}.img", k.initramfs));
                let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                (
                    initrd.is_file() && same(&image, &modules.join("vmlinuz")),
                    size(&image) + size(&initrd),
                )
            }
            None => (false, 0),
        };
        Ok(Machine {
            facts,
            boot_id,
            cmdline: fsutil::read_attr("/etc/kernel/cmdline"),
            running,
            kernel_current,
            unified: Path::new(UKI_CONF).exists(),
            systemd_boot: Path::new(ENTRIES).is_dir(),
            boot_free: fsutil::free_bytes(Path::new("/boot")).unwrap_or(0),
            image_bytes,
        })
    }

    fn current(&self) -> Option<&Entry> {
        let text = fsutil::read_capped(&Path::new(ENTRIES).join(KNOWN_GOOD_ENTRY), 1 << 16).ok()?;
        let n = snapshot::booted_snapshot(&text)?;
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
        if self.unified {
            return Some("Secure Boot signs the kernel command line, so a boot entry for a snapshot cannot be added".into());
        }
        if !self.systemd_boot {
            return Some(format!(
                "{ENTRIES} does not exist; the known-good entry needs systemd-boot (GRUB installations use GRUB's own recovery entries)"
            ));
        }
        let Some(cmdline) = &self.cmdline else {
            return Some("/etc/kernel/cmdline is missing".into());
        };
        if snapshot_cmdline(cmdline, 0).is_none() {
            return Some(format!(
                "/etc/kernel/cmdline does not mount the root subvolume with {ROOT_FLAGS}"
            ));
        }
        if self.running.is_none() || !self.kernel_current {
            return Some("the kernel in /boot is not the one running now (it was updated since this boot); the next boot is marked instead".into());
        }
        if self.marked() {
            return Some("this boot is already the last known-good state".into());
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
        let (Some(k), Some(cmdline)) = (&self.running, &self.cmdline) else {
            bail!("the running kernel or /etc/kernel/cmdline is unknown");
        };
        let Some(entry) = known_good_entry(k, cmdline, snap) else {
            bail!("/etc/kernel/cmdline does not mount the root subvolume with {ROOT_FLAGS}");
        };
        let dir = dir_of(snap.number);
        let keep = "The previous known-good entry still works; the next boot tries again.";
        let mut v = Vec::new();
        for file in [k.image.clone(), format!("{}.img", k.initramfs)] {
            v.push(Step::new(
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
        let path = format!("{ENTRIES}/{KNOWN_GOOD_ENTRY}");
        let next = format!("{path}.new");
        v.push(write_file_step(&next, &entry, 0o644));
        v.push(Step::new(
            "Switch the known-good boot entry",
            "mv",
            ["-f", "--", next.as_str(), path.as_str()],
            keep,
        ));
        let old: Vec<u32> = self
            .facts
            .snapshots
            .iter()
            .filter(|e| is_known_good(e) && e.number != snap.number)
            .map(|e| e.number)
            .collect();
        let tidy =
            "Harmless: the new known-good entry is in place; the next mark removes the rest.";
        let stale: Vec<String> = std::fs::read_dir(KNOWN_GOOD_DIR)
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
            v.push(Step::new(
                "Delete the previous known-good kernel copies",
                "rm",
                args,
                tidy,
            ));
        }
        if !old.is_empty() {
            let mut args = vec![
                "-c".to_string(),
                rot_core::snapshot::DEFAULT_CONFIG.into(),
                "delete".into(),
            ];
            args.extend(old.iter().map(u32::to_string));
            v.push(Step::new(
                "Delete the previous known-good snapshots",
                "snapper",
                args,
                tidy,
            ));
        }
        Ok(v)
    }
}

pub fn removal_steps(snapshots: &[Entry]) -> Vec<Step> {
    let mut v = Vec::new();
    let entry = format!("{ENTRIES}/{KNOWN_GOOD_ENTRY}");
    let leftover = "Only Rot's recovery files are left; delete them by hand.";
    if Path::new(&entry).exists() || Path::new(KNOWN_GOOD_DIR).exists() {
        v.push(Step::new(
            "Delete the known-good boot entry and its kernel copies",
            "rm",
            ["-rf", "--", entry.as_str(), KNOWN_GOOD_DIR],
            leftover,
        ));
    }
    let numbers: Vec<String> = snapshots
        .iter()
        .filter(|e| is_known_good(e))
        .map(|e| e.number.to_string())
        .collect();
    if !numbers.is_empty() {
        let mut args = vec![
            "-c".to_string(),
            rot_core::snapshot::DEFAULT_CONFIG.into(),
            "delete".into(),
        ];
        args.extend(numbers);
        v.push(Step::new(
            "Delete the known-good snapshots",
            "snapper",
            args,
            leftover,
        ));
    }
    v
}
