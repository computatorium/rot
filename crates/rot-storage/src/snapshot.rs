//! Snapshots and rollback of Rot's btrfs root.
//!
//! Layout (from the installer): the btrfs top level holds `@` (mounted as
//! `/` by name: `rootflags=subvol=@`, fstab `subvol=/@`), `@snapshots`
//! (mounted at `/.snapshots`, snapper's config `root`) and `@home`, `@log`,
//! `@pkg`. snap-pac makes a pre/post pair around every pacman transaction.
//!
//! **Rollback** replaces `@` by a writable copy of a snapshot, keeping the
//! current root as `@rot-before-rollback-<stamp>`: snapshot `N` →
//! `@rot-rollback-<stamp>`, rename `@` away, rename the copy to `@`. Boot
//! entries name `subvol=@`, so nothing else changes — except the kernels:
//! with `/boot` on its own partition (systemd-boot on the ESP or XBOOTLDR,
//! GRUB's BIOS /boot) the images there belong to the current root, so the
//! rolled-back root's kernels are installed again with Arch's own pacman
//! hook script (`/usr/share/libalpm/scripts/mkinitcpio install`, which copies
//! `vmlinuz` and builds the initramfs) inside `systemd-nspawn`. The same
//! steps run on the running system (effective at the next boot) and from
//! the live medium (`--device`), where nothing is mounted beforehand.
//!
//! Why not boot snapshots directly: systemd-boot cannot read btrfs, and
//! grub-btrfs needs GRUB with the kernels inside the snapshots; limine's
//! snapshot integration is AUR-only. Rolling back with one previewed command
//! (from the installed system or the live medium) works with every boot
//! loader Rot installs.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::steps::Step;

/// Where the steps mount the btrfs top level (and `/boot` when needed).
pub const WORK_DIR: &str = "/run/rot-rollback";
/// The root subvolume of Rot's layout.
pub const ROOT_SUBVOL: &str = "@";
/// The snapper subvolume (mounted at `/.snapshots`).
pub const SNAPSHOTS_SUBVOL: &str = "@snapshots";
/// Prefix of the subvolume that keeps the root replaced by a rollback.
pub const BEFORE_PREFIX: &str = "@rot-before-rollback-";

/// One snapper snapshot (`<n>/info.xml`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub number: u32,
    /// `single`, `pre` or `post`.
    pub kind: String,
    /// The `pre` snapshot of a `post` one.
    pub pre_number: Option<u32>,
    /// UTC, as snapper writes it (`2026-12-09 10:11:12`).
    pub date: String,
    pub description: String,
    pub cleanup: String,
    /// snap-pac's `userdata` (`important=yes` for kernel updates), `key=value` pairs.
    pub userdata: Vec<(String, String)>,
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(&xml[start..end])
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Parse snapper's `info.xml`. `None` when it is not one.
pub fn parse_info(xml: &str) -> Option<Entry> {
    let body = tag(xml, "snapshot")?;
    let number: u32 = tag(body, "num")?.trim().parse().ok()?;
    let mut userdata = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find("<userdata>") {
        let after = &rest[i..];
        let Some(ud) = tag(after, "userdata") else {
            break;
        };
        if let (Some(k), Some(v)) = (tag(ud, "key"), tag(ud, "value")) {
            userdata.push((unescape(k.trim()), unescape(v.trim())));
        }
        rest = &after["<userdata>".len()..];
    }
    Some(Entry {
        number,
        kind: tag(body, "type").map_or("single".into(), |t| t.trim().to_string()),
        pre_number: tag(body, "pre_num").and_then(|n| n.trim().parse().ok()),
        date: tag(body, "date")
            .map(|d| d.trim().to_string())
            .unwrap_or_default(),
        description: tag(body, "description")
            .map(|d| unescape(d.trim()))
            .unwrap_or_default(),
        cleanup: tag(body, "cleanup")
            .map(|d| d.trim().to_string())
            .unwrap_or_default(),
        userdata,
    })
}

/// The snapshots in a snapper directory (`/.snapshots`, or `@snapshots` on a
/// mounted top level), by number. Entries without a readable `info.xml` or
/// without a `snapshot` subvolume are skipped.
pub fn list(dir: &Path) -> Result<Vec<Entry>> {
    let rd = std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(n) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        if !e.path().join("snapshot").is_dir() {
            continue;
        }
        if let Some(entry) = std::fs::read_to_string(e.path().join("info.xml"))
            .ok()
            .as_deref()
            .and_then(parse_info)
            .filter(|i| i.number == n)
        {
            out.push(entry);
        }
    }
    out.sort_by_key(|e| e.number);
    Ok(out)
}

/// A kernel installed in a root tree: `usr/lib/modules/<version>/` with a
/// `pkgbase` file (every Arch kernel package ships one) and `vmlinuz`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledKernel {
    pub version: String,
    pub pkgbase: String,
}

/// The kernels of the root tree at `root`.
pub fn kernels(root: &Path) -> Vec<InstalledKernel> {
    let dir = root.join("usr/lib/modules");
    let mut out: Vec<InstalledKernel> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let version = e.file_name().into_string().ok()?;
                    let pkgbase = std::fs::read_to_string(e.path().join("pkgbase")).ok()?;
                    e.path().join("vmlinuz").is_file().then(|| InstalledKernel {
                        version,
                        pkgbase: pkgbase.trim().to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.version.cmp(&b.version));
    out
}

/// One line of `/proc/self/mountinfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountInfo {
    /// The mounted directory of the file system (`/@` for a btrfs subvolume).
    pub fs_root: String,
    pub mount_point: String,
    pub fstype: String,
    pub source: String,
    pub super_options: String,
}

fn unoctal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse_mountinfo(text: &str) -> Vec<MountInfo> {
    text.lines()
        .filter_map(|l| {
            let (left, right) = l.split_once(" - ")?;
            let f: Vec<&str> = left.split(' ').collect();
            let r: Vec<&str> = right.split(' ').collect();
            (f.len() >= 6 && r.len() >= 3).then(|| MountInfo {
                fs_root: unoctal(f[3]),
                mount_point: unoctal(f[4]),
                fstype: r[0].to_string(),
                source: unoctal(r[1]),
                super_options: r[2].to_string(),
            })
        })
        .collect()
}

/// The last mount at `path` (the visible one).
pub fn mount_at<'a>(mounts: &'a [MountInfo], path: &str) -> Option<&'a MountInfo> {
    mounts.iter().rev().find(|m| m.mount_point == path)
}

/// The partition holding `/boot` when it is not on the root file system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootMount {
    /// Block device (`/dev/vda1`).
    pub device: String,
    pub fstype: String,
    /// Where it is mounted now (`/boot` on the running system); `None`: the
    /// steps mount it under [`WORK_DIR`] and unmount it afterwards.
    pub mounted_at: Option<String>,
}

/// What a rollback needs to know, read from the running system
/// ([`Facts::running`]) or a btrfs device ([`Facts::from_top_level`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    /// The btrfs device (`/dev/mapper/cryptroot`, `/dev/vda2`).
    pub device: String,
    /// Whether the steps run on the system whose root they replace.
    pub running: bool,
    pub snapshots: Vec<Entry>,
    /// `/boot` on its own partition, if so.
    pub boot: Option<BootMount>,
    /// Kernels of every snapshot, by number.
    pub kernels: BTreeMap<u32, Vec<InstalledKernel>>,
}

/// The root mount, or why a rollback is not possible here.
fn check_layout<'a>(
    root: Option<&'a MountInfo>,
    snaps: Option<&MountInfo>,
) -> Result<&'a MountInfo, String> {
    let Some(root) = root else {
        return Err("/ is not in the mount table".into());
    };
    if root.fstype != "btrfs" {
        return Err(format!(
            "the root file system is {}; snapshots and rollback need Rot's btrfs layout",
            root.fstype
        ));
    }
    if root.fs_root != format!("/{ROOT_SUBVOL}") {
        return Err(format!(
            "/ is the btrfs subvolume {:?}, not {ROOT_SUBVOL}: this system was not installed with Rot's layout, or it already runs from a snapshot (finish that rollback by rebooting first)",
            root.fs_root
        ));
    }
    match snaps {
        Some(s) if s.fs_root == format!("/{SNAPSHOTS_SUBVOL}") && s.source == root.source => {
            Ok(root)
        }
        _ => Err(format!(
            "/.snapshots is not the {SNAPSHOTS_SUBVOL} subvolume of the root file system (snapper is not set up as the installer does it)"
        )),
    }
}

/// `/dev/disk/by-uuid/<uuid>` (or the given device) for an fstab source.
fn fstab_device(spec: &str) -> String {
    match spec.split_once('=') {
        Some(("UUID", u)) => format!("/dev/disk/by-uuid/{u}"),
        Some(("PARTUUID", u)) => format!("/dev/disk/by-partuuid/{u}"),
        Some(("LABEL", l)) => format!("/dev/disk/by-label/{l}"),
        _ => spec.to_string(),
    }
}

/// The `/boot` entry of an fstab, if `/boot` is its own file system.
pub fn fstab_boot(fstab: &str) -> Option<(String, String)> {
    fstab.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() >= 3 && !f[0].starts_with('#') && f[1] == "/boot")
            .then(|| (fstab_device(f[0]), f[2].to_string()))
    })
}

impl Facts {
    /// The running system: `/` must be subvolume `@`, `/.snapshots` the
    /// `@snapshots` subvolume of the same file system. Needs root (snapper's
    /// directory is not world-readable).
    pub fn running() -> Result<Facts> {
        let text = std::fs::read_to_string("/proc/self/mountinfo")
            .context("reading /proc/self/mountinfo")?;
        let mounts = parse_mountinfo(&text);
        let root = check_layout(mount_at(&mounts, "/"), mount_at(&mounts, "/.snapshots"))
            .map_err(|why| anyhow::anyhow!("Rollback is not possible here: {why}."))?;
        let boot = mount_at(&mounts, "/boot")
            .filter(|b| b.source != root.source)
            .map(|b| BootMount {
                device: b.source.clone(),
                fstype: b.fstype.clone(),
                mounted_at: Some("/boot".into()),
            });
        let snapshots = list(Path::new("/.snapshots"))?;
        let kernels = snapshots
            .iter()
            .map(|s| {
                let p = format!("/.snapshots/{}/snapshot", s.number);
                (s.number, kernels(Path::new(&p)))
            })
            .collect();
        Ok(Facts {
            device: root.source.clone(),
            running: true,
            snapshots,
            boot,
            kernels,
        })
    }

    /// A btrfs file system mounted (read-only is enough) at `top` with
    /// `subvolid=5`, from the live medium: snapshots in `@snapshots`, the
    /// `/boot` partition from `@/etc/fstab`.
    pub fn from_top_level(device: &str, top: &Path) -> Result<Facts> {
        if !top.join(ROOT_SUBVOL).is_dir() || !top.join(SNAPSHOTS_SUBVOL).is_dir() {
            bail!(
                "{device} does not have Rot's btrfs layout (subvolumes {ROOT_SUBVOL} and {SNAPSHOTS_SUBVOL} at the top level)."
            );
        }
        let snapshots = list(&top.join(SNAPSHOTS_SUBVOL))?;
        let kernels = snapshots
            .iter()
            .map(|s| {
                let p = top
                    .join(SNAPSHOTS_SUBVOL)
                    .join(s.number.to_string())
                    .join("snapshot");
                (s.number, kernels(&p))
            })
            .collect();
        let fstab = std::fs::read_to_string(top.join(ROOT_SUBVOL).join("etc/fstab"))
            .with_context(|| format!("reading {ROOT_SUBVOL}/etc/fstab on {device}"))?;
        let boot = fstab_boot(&fstab).map(|(device, fstype)| BootMount {
            device,
            fstype,
            mounted_at: None,
        });
        Ok(Facts {
            device: device.into(),
            running: false,
            snapshots,
            boot,
            kernels,
        })
    }
}

/// [`Facts::from_top_level`] for an unmounted btrfs device (from the live
/// medium; open an encrypted root with `cryptsetup open` first): the top
/// level is mounted read-only on a private directory while it is read.
pub fn read_device(device: &str, cancel: &rot_sys::cancel::CancelToken) -> Result<Facts> {
    crate::inspect::with_mounted_ro(
        device,
        "btrfs",
        "subvolid=5",
        rot_sys::process::Elevation::None,
        cancel,
        |top| Facts::from_top_level(device, top),
    )
}

/// A reviewed rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollback {
    pub snapshot: Entry,
    pub device: String,
    /// Name the current root keeps.
    pub before: String,
    pub kernels: Vec<InstalledKernel>,
    pub boot: Option<BootMount>,
    pub running: bool,
    pub steps: Vec<Step>,
}

impl Rollback {
    pub fn describe(&self) -> Vec<String> {
        let s = &self.snapshot;
        let mut v = vec![format!(
            "Roll back the root file system on {} to snapshot {} ({} {}, {}).",
            self.device,
            s.number,
            s.kind,
            s.date,
            if s.description.is_empty() {
                "no description"
            } else {
                &s.description
            }
        )];
        v.push(format!(
            "The current root is kept as the subvolume {} (nothing is deleted); /home, /var/log, the package cache and the snapshots are not changed.",
            self.before
        ));
        match &self.boot {
            Some(b) => v.push(format!(
                "Kernels on {} are reinstalled from the snapshot: {}.",
                b.device,
                self.kernels
                    .iter()
                    .map(|k| format!("{} {}", k.pkgbase, k.version))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            None => {
                v.push("The kernels are inside the root file system and roll back with it.".into())
            }
        }
        if self.running {
            v.push("It takes effect at the next boot: reboot right after it, and change nothing before (changes made meanwhile stay in the old root).".into());
        }
        v
    }
}

/// Plan a rollback to snapshot `number`. `stamp` (UTC, `YYYYMMDDTHHMMSS`)
/// names the kept root and the new subvolume. Pure.
pub fn plan_rollback(facts: &Facts, number: u32, stamp: &str) -> Result<Rollback> {
    if stamp.is_empty() || !stamp.chars().all(|c| c.is_ascii_alphanumeric()) {
        bail!("invalid time stamp {stamp:?}");
    }
    let Some(snapshot) = facts.snapshots.iter().find(|s| s.number == number).cloned() else {
        bail!(
            "There is no snapshot {number}. Snapshots: {}.",
            if facts.snapshots.is_empty() {
                "none".to_string()
            } else {
                facts
                    .snapshots
                    .iter()
                    .map(|s| s.number.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
    };
    let kernels = facts.kernels.get(&number).cloned().unwrap_or_default();
    if facts.boot.is_some() && kernels.is_empty() {
        bail!(
            "Snapshot {number} contains no kernel (usr/lib/modules/*/vmlinuz with pkgbase), so the boot partition could not be made to match it. Choose another snapshot."
        );
    }
    let top = format!("{WORK_DIR}/top");
    let new = format!("@rot-rollback-{stamp}");
    let before = format!("{BEFORE_PREFIX}{stamp}");
    let at = |n: &str| format!("{top}/{n}");
    let device = facts.device.as_str();
    let unmount = format!("umount {top}");
    let mut v = vec![
        Step::new(
            "Create the work directory",
            "mkdir",
            ["-p", top.as_str()],
            "Nothing was changed.",
        ),
        Step::new(
            format!("Mount the btrfs top level of {device}"),
            "mount",
            ["-t", "btrfs", "-o", "subvolid=5", device, top.as_str()],
            "Nothing was changed.",
        ),
        Step::new(
            format!("Make a writable copy of snapshot {number}"),
            "btrfs",
            [
                "subvolume",
                "snapshot",
                &format!("{top}/{SNAPSHOTS_SUBVOL}/{number}/snapshot"),
                &at(&new),
            ],
            format!(
                "Nothing was changed; a partial copy {new} may exist (`btrfs subvolume delete {}`), then `{unmount}`.",
                at(&new)
            ),
        ),
        Step::new(
            format!("Keep the current root as {before}"),
            "mv",
            ["-T", &at(ROOT_SUBVOL), &at(&before)],
            format!(
                "The root is unchanged. Remove the copy with `btrfs subvolume delete {}`, then `{unmount}`.",
                at(&new)
            ),
        ),
        Step::new(
            format!("Make the copy of snapshot {number} the root ({ROOT_SUBVOL})"),
            "mv",
            ["-T", &at(&new), &at(ROOT_SUBVOL)],
            format!(
                "There is no {ROOT_SUBVOL} now and the system cannot boot: put the old root back with `mv -T {} {}`.",
                at(&before),
                at(ROOT_SUBVOL)
            ),
        ),
    ];
    if let Some(b) = &facts.boot {
        let bind = match &b.mounted_at {
            Some(m) => m.clone(),
            None => {
                let m = format!("{WORK_DIR}/boot");
                v.push(Step::new(
                    "Create the boot mount point",
                    "mkdir",
                    ["-p", m.as_str()],
                    "The root is rolled back; the kernels are not reinstalled yet.",
                ));
                v.push(Step::new(
                    format!("Mount the boot partition {}", b.device),
                    "mount",
                    ["-t", b.fstype.as_str(), b.device.as_str(), m.as_str()],
                    "The root is rolled back but the boot partition still holds the newer kernels: mount it and repeat the next step.",
                ));
                m
            }
        };
        let targets: String = kernels
            .iter()
            .map(|k| format!("usr/lib/modules/{}/vmlinuz\n", k.version))
            .collect();
        v.push(
            Step::new(
                format!("Install the snapshot's kernels and initramfs images into {}", b.device),
                "systemd-nspawn",
                [
                    "--quiet",
                    "--register=no",
                    "--machine=rot-rollback",
                    "--pipe",
                    "--directory",
                    &at(ROOT_SUBVOL),
                    &format!("--bind={bind}:/boot"),
                    "--",
                    "/usr/share/libalpm/scripts/mkinitcpio",
                    "install",
                ],
                format!(
                    "The root is rolled back, but /boot may still hold kernels that do not match its modules. Repeat this step (`printf '{}' | systemd-nspawn --quiet --register=no --machine=rot-rollback --pipe --directory {} --bind={bind}:/boot -- /usr/share/libalpm/scripts/mkinitcpio install`), or undo the rollback: `mv -T {} {}-failed; mv -T {} {}`.",
                    targets.replace('\n', "\\n"),
                    at(ROOT_SUBVOL),
                    at(ROOT_SUBVOL),
                    at(&new),
                    at(&before),
                    at(ROOT_SUBVOL)
                ),
            )
            .text(targets),
        );
        if b.mounted_at.is_none() {
            v.push(Step::new(
                "Unmount the boot partition",
                "umount",
                [format!("{WORK_DIR}/boot")],
                "Harmless: the rollback is complete.",
            ));
        }
    }
    v.push(Step::new(
        "Unmount the btrfs top level",
        "umount",
        [top.as_str()],
        "Harmless: the rollback is complete.",
    ));
    Ok(Rollback {
        snapshot,
        device: facts.device.clone(),
        before,
        kernels,
        boot: facts.boot.clone(),
        running: facts.running,
        steps: v,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = r#"<?xml version="1.0"?>
<snapshot>
  <type>post</type>
  <num>12</num>
  <date>2026-12-09 10:11:12</date>
  <pre_num>11</pre_num>
  <description>pacman -S foo &amp; bar</description>
  <cleanup>number</cleanup>
  <userdata>
    <key>important</key>
    <value>yes</value>
  </userdata>
</snapshot>
"#;

    #[test]
    fn info_xml() {
        let e = parse_info(INFO).unwrap();
        assert_eq!(e.number, 12);
        assert_eq!(e.kind, "post");
        assert_eq!(e.pre_number, Some(11));
        assert_eq!(e.description, "pacman -S foo & bar");
        assert_eq!(e.userdata, vec![("important".into(), "yes".into())]);
        assert!(parse_info("<x/>").is_none());
    }

    #[test]
    fn mountinfo() {
        let t = "29 1 0:25 /@ / rw,noatime shared:1 - btrfs /dev/mapper/cryptroot rw,compress=zstd:3,subvol=/@\n\
                 40 29 0:25 /@snapshots /.snapshots rw shared:2 - btrfs /dev/mapper/cryptroot rw,subvol=/@snapshots\n\
                 41 29 254:1 / /boot rw - vfat /dev/vda1 rw,umask=0077\n\
                 42 29 0:30 / /mnt/with\\040space rw - tmpfs tmpfs rw\n";
        let m = parse_mountinfo(t);
        assert_eq!(m.len(), 4);
        assert_eq!(m[3].mount_point, "/mnt/with space");
        assert!(check_layout(mount_at(&m, "/"), mount_at(&m, "/.snapshots")).is_ok());
        let mut other = m.clone();
        other[0].fs_root = "/@snapshots/3/snapshot".into();
        assert!(
            check_layout(mount_at(&other, "/"), mount_at(&other, "/.snapshots"))
                .unwrap_err()
                .contains("runs from a snapshot")
        );
        assert!(check_layout(mount_at(&m, "/"), None).is_err());
    }

    #[test]
    fn fstab_boot_entry() {
        let f = "# c\nUUID=abc / btrfs subvol=/@ 0 0\nUUID=1234-ABCD /boot vfat umask=0077 0 2\n";
        assert_eq!(
            fstab_boot(f),
            Some(("/dev/disk/by-uuid/1234-ABCD".into(), "vfat".into()))
        );
        assert_eq!(fstab_boot("UUID=abc / ext4 defaults 0 1\n"), None);
    }

    fn facts(boot: Option<BootMount>) -> Facts {
        Facts {
            device: "/dev/mapper/cryptroot".into(),
            running: true,
            snapshots: vec![parse_info(INFO).unwrap()],
            boot,
            kernels: [(
                12,
                vec![InstalledKernel {
                    version: "6.18.1-arch1-1".into(),
                    pkgbase: "linux".into(),
                }],
            )]
            .into(),
        }
    }

    #[test]
    fn rollback_steps_order_and_kernels() {
        let f = facts(Some(BootMount {
            device: "/dev/vda1".into(),
            fstype: "vfat".into(),
            mounted_at: Some("/boot".into()),
        }));
        let r = plan_rollback(&f, 12, "20261209T101112").unwrap();
        let argv: Vec<String> = r
            .steps
            .iter()
            .map(|s| format!("{} {}", s.program, s.args.join(" ")))
            .collect();
        assert_eq!(
            argv[2],
            "btrfs subvolume snapshot /run/rot-rollback/top/@snapshots/12/snapshot /run/rot-rollback/top/@rot-rollback-20261209T101112"
        );
        assert_eq!(
            argv[3],
            "mv -T /run/rot-rollback/top/@ /run/rot-rollback/top/@rot-before-rollback-20261209T101112"
        );
        assert_eq!(
            argv[4],
            "mv -T /run/rot-rollback/top/@rot-rollback-20261209T101112 /run/rot-rollback/top/@"
        );
        assert!(argv[5].starts_with("systemd-nspawn") && argv[5].contains("--bind=/boot:/boot"));
        assert_eq!(
            r.steps[5].input,
            crate::steps::StepInput::Text("usr/lib/modules/6.18.1-arch1-1/vmlinuz\n".into())
        );
        assert_eq!(argv.last().unwrap(), "umount /run/rot-rollback/top");
        assert!(plan_rollback(&f, 3, "x").is_err());
        assert!(plan_rollback(&f, 12, "a b").is_err());
    }

    #[test]
    fn rollback_from_the_live_medium_mounts_boot() {
        let mut f = facts(Some(BootMount {
            device: "/dev/disk/by-uuid/1234-ABCD".into(),
            fstype: "vfat".into(),
            mounted_at: None,
        }));
        f.running = false;
        let r = plan_rollback(&f, 12, "1").unwrap();
        let progs: Vec<&str> = r.steps.iter().map(|s| s.program.as_str()).collect();
        assert_eq!(
            progs,
            [
                "mkdir",
                "mount",
                "btrfs",
                "mv",
                "mv",
                "mkdir",
                "mount",
                "systemd-nspawn",
                "umount",
                "umount"
            ]
        );
        // Kernels inside the root: nothing to reinstall.
        let r = plan_rollback(&facts(None), 12, "1").unwrap();
        assert_eq!(r.steps.len(), 6);
        // A separate /boot but no kernel in the snapshot: refused.
        let mut f = facts(Some(BootMount {
            device: "/dev/vda1".into(),
            fstype: "vfat".into(),
            mounted_at: None,
        }));
        f.kernels.clear();
        assert!(plan_rollback(&f, 12, "1").is_err());
    }
}
