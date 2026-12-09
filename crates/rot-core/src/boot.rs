//! Boot configuration as it is: loader, entries, default, timeout, installed
//! kernels against their images and entries, EFI system partition space.
//!
//! Read-only and unprivileged where the system allows: systemd-boot's EFI
//! variables (readable by everyone) give the entries of the current boot
//! when the ESP itself is not readable; `bootctl list` adds titles and
//! kernel paths when it is. Changes are [`Step`]s (`bootctl set-default`,
//! `bootctl set-timeout`, `grub-set-default`) the caller previews and runs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use rot_sys::cancel::CancelToken;
use rot_sys::fsutil::{self, Mount};
use rot_sys::process::Cmd;
use serde::Serialize;

use crate::step::Step;

/// systemd's loader interface vendor GUID (`LoaderInfo`, `LoaderEntries`, …).
pub const LOADER_GUID: &str = "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";
const EFIVARS: &str = "/sys/firmware/efi/efivars";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Loader {
    SystemdBoot,
    Grub,
    Unknown,
}

impl Loader {
    pub fn name(self) -> &'static str {
        match self {
            Loader::SystemdBoot => "systemd-boot",
            Loader::Grub => "GRUB",
            Loader::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// What `set-default` takes: the entry id (systemd-boot) or the menu
    /// path `Submenu>Title` (GRUB).
    pub id: String,
    pub title: Option<String>,
    /// Kernel image the entry boots, if known.
    pub linux: Option<String>,
    pub default: bool,
    /// The entry this boot was started from.
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Space {
    pub mount: PathBuf,
    pub free: u64,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Kernel {
    /// Package (`linux`, `linux-lts`).
    pub pkgbase: String,
    pub version: String,
    /// Boot images the mkinitcpio preset builds (kernel, initramfs or UKI)
    /// that are missing; `None` when they could not be checked.
    pub missing: Option<Vec<String>>,
    /// An initramfs older than the kernel image next to it.
    pub stale: Vec<String>,
    /// Whether a boot entry starts this kernel (`None`: unknown).
    pub in_entries: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct BootInfo {
    pub uefi: bool,
    pub loader: Loader,
    /// e.g. `systemd-boot 258.1`, from the loader itself.
    pub loader_version: Option<String>,
    pub esp: Option<Space>,
    /// A separate /boot (XBOOTLDR or ext4) when it is not the ESP.
    pub boot: Option<Space>,
    pub entries: Vec<Entry>,
    /// False when only entry ids are known (ESP not readable).
    pub entries_detailed: bool,
    pub default: Option<String>,
    pub timeout: Option<String>,
    pub kernels: Vec<Kernel>,
    pub notes: Vec<String>,
}

// ── EFI variables ──────────────────────────────────────────────────────────

/// Decode an efivarfs file: 4 attribute bytes, then UTF-16LE text.
pub fn decode_efivar(raw: &[u8]) -> Option<String> {
    let data = raw.get(4..)?;
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    Some(
        String::from_utf16_lossy(&units)
            .trim_end_matches('\0')
            .to_string(),
    )
}

fn loader_var(name: &str) -> Option<String> {
    let p = Path::new(EFIVARS).join(format!("{name}-{LOADER_GUID}"));
    let raw = rot_sys::fsutil::read_bytes_capped(&p, 64 << 10).ok()?;
    if raw.len() > 64 << 10 {
        return None;
    }
    decode_efivar(&raw).filter(|s| !s.is_empty())
}

// ── systemd-boot ───────────────────────────────────────────────────────────

/// Parse `bootctl list --json=short`.
pub fn parse_bootctl_list(json: &str) -> Result<Vec<Entry>> {
    let v: serde_json::Value = serde_json::from_str(json)?;
    let arr = v.as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(arr
        .iter()
        .filter_map(|e| {
            let s = |k: &str| e.get(k).and_then(|x| x.as_str()).map(String::from);
            let b = |k: &str| e.get(k).and_then(serde_json::Value::as_bool) == Some(true);
            Some(Entry {
                id: s("id")?,
                title: s("showTitle").or_else(|| s("title")),
                linux: s("linux").or_else(|| s("path").filter(|p| p.ends_with(".efi"))),
                default: b("isDefault"),
                selected: b("isSelected"),
            })
        })
        .collect())
}

/// `key value` lines of `loader.conf` (comments and blanks skipped).
pub fn parse_loader_conf(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (k, v) = l.split_once(char::is_whitespace)?;
            Some((k.to_string(), v.trim().to_string()))
        })
        .collect()
}

// ── GRUB ───────────────────────────────────────────────────────────────────

/// First quoted or bare word after a keyword (`menuentry 'Arch Linux' …`).
fn first_word(s: &str) -> Option<String> {
    let s = s.trim_start();
    let q = s.chars().next()?;
    if q == '\'' || q == '"' {
        let rest = &s[1..];
        let end = rest.find(q)?;
        Some(rest[..end].to_string())
    } else {
        s.split_whitespace().next().map(String::from)
    }
}

/// Menu entries of a `grub.cfg`: id is the `>`-joined menu path
/// (`grub-set-default` accepts it), linux is the first `linux` line.
pub fn parse_grub_cfg(text: &str) -> (Vec<Entry>, Option<String>) {
    let mut entries: Vec<Entry> = Vec::new();
    let mut stack: Vec<(Option<String>, i32)> = Vec::new();
    let mut depth = 0i32;
    let mut timeout = None;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('#') {
            continue;
        }
        if let Some(rest) = l.strip_prefix("set timeout=") {
            timeout = Some(rest.trim_matches(['"', '\'']).to_string());
        }
        let kind = if let Some(r) = l.strip_prefix("menuentry ") {
            Some((false, r))
        } else {
            l.strip_prefix("submenu ").map(|r| (true, r))
        };
        if let Some((submenu, rest)) = kind
            && let Some(title) = first_word(rest)
        {
            let mut path: Vec<String> = stack.iter().filter_map(|(t, _)| t.clone()).collect();
            path.push(title.clone());
            if !submenu {
                entries.push(Entry {
                    id: path.join(">"),
                    title: Some(title.clone()),
                    ..Entry::default()
                });
            }
            stack.push((submenu.then_some(title), depth));
        } else if let Some(k) = l
            .strip_prefix("linux")
            .filter(|r| r.starts_with([' ', '\t']))
            && let Some(e) = entries.last_mut()
            && e.linux.is_none()
            && stack.last().is_some_and(|(t, _)| t.is_none())
        {
            e.linux = k.split_whitespace().next().map(String::from);
        }
        for c in l.chars() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    while stack.last().is_some_and(|(_, d)| *d >= depth) {
                        stack.pop();
                    }
                }
                _ => {}
            }
        }
    }
    (entries, timeout)
}

/// `KEY=value` assignments of a shell-style file (`/etc/default/grub`,
/// grubenv, mkinitcpio presets); quotes stripped, arrays kept raw.
pub fn parse_assignments(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let k = k.trim();
            if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            Some((
                k.to_string(),
                v.trim().trim_matches(['"', '\'']).to_string(),
            ))
        })
        .collect()
}

// ── kernels ────────────────────────────────────────────────────────────────

/// Images a mkinitcpio preset builds: `ALL_kver` and, per preset in
/// `PRESETS`, its UKI or initramfs. Returns (kernel image, built images).
pub fn preset_images(text: &str) -> (Option<String>, Vec<String>) {
    let a = parse_assignments(text);
    let presets: Vec<String> = a
        .get("PRESETS")
        .map(|p| {
            p.trim_matches(['(', ')'])
                .split_whitespace()
                .map(|s| s.trim_matches(['"', '\'']).to_string())
                .collect()
        })
        .unwrap_or_default();
    let mut images = Vec::new();
    for p in presets {
        if let Some(uki) = a.get(&format!("{p}_uki")).filter(|s| !s.is_empty()) {
            images.push(uki.clone());
        } else if let Some(img) = a.get(&format!("{p}_image")).filter(|s| !s.is_empty()) {
            images.push(img.clone());
        }
    }
    (a.get("ALL_kver").cloned(), images)
}

/// Whether an entry starts the kernel `pkgbase`.
pub fn entry_boots(e: &Entry, pkgbase: &str) -> bool {
    let image = format!("vmlinuz-{pkgbase}");
    if let Some(l) = &e.linux {
        let file = l.rsplit('/').next().unwrap_or(l);
        if file == image {
            return true;
        }
        if l.ends_with(".efi") {
            let stem = file.trim_end_matches(".efi");
            return stem.ends_with(pkgbase) || stem.ends_with(&format!("{pkgbase}-fallback"));
        }
        return false;
    }
    let stem = e.id.trim_end_matches(".conf").trim_end_matches(".efi");
    stem == pkgbase
        || stem.ends_with(&format!("-{pkgbase}"))
        || stem.ends_with(&format!("-{pkgbase}-fallback"))
}

fn exists(p: &str) -> Option<bool> {
    Path::new(p).try_exists().ok()
}

fn mtime(p: &str) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

fn kernels(entries: &[Entry], entries_known: bool, detailed: bool) -> Vec<Kernel> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/usr/lib/modules") else {
        return out;
    };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        let Some(pkgbase) = fsutil::read_attr(d.join("pkgbase")) else {
            continue;
        };
        let version = d
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let preset = fsutil::read_capped(
            Path::new(&format!("/etc/mkinitcpio.d/{pkgbase}.preset")),
            64 << 10,
        )
        .ok();
        let (missing, stale) = match &preset {
            Some(text) => {
                let (kimg, images) = preset_images(text);
                let mut missing = Some(Vec::new());
                let mut stale = Vec::new();
                for p in kimg.iter().chain(&images) {
                    match exists(p) {
                        Some(false) => {
                            if let Some(m) = missing.as_mut() {
                                m.push(p.clone());
                            }
                        }
                        Some(true) => {}
                        None => missing = None,
                    }
                }
                if let Some(k) = kimg.as_deref().and_then(mtime) {
                    stale = images
                        .iter()
                        .filter(|i| !i.ends_with(".efi"))
                        .filter(|i| mtime(i).is_some_and(|t| t < k))
                        .cloned()
                        .collect();
                }
                (missing, stale)
            }
            None => (None, Vec::new()),
        };
        let found = entries.iter().any(|e| entry_boots(e, &pkgbase));
        let in_entries = if !entries_known {
            None
        } else if found || detailed {
            Some(found)
        } else {
            // Only ids known: a non-matching id may still boot it.
            None
        };
        out.push(Kernel {
            pkgbase,
            version,
            missing,
            stale,
            in_entries,
        });
    }
    out
}

// ── assembly ───────────────────────────────────────────────────────────────

/// ESP candidates where an automount (systemd-gpt-auto, `x-systemd.automount`)
/// has not fired yet.
const ESP_POINTS: [&str; 3] = ["/efi", "/boot", "/boot/efi"];

/// The mount table after touching automounted ESP candidates, so an ESP
/// mounted on demand is seen (opening the directory triggers the mount even
/// when listing it is not permitted).
fn mounts_with_esp() -> Vec<Mount> {
    let mounts = fsutil::mounts();
    let pending = ESP_POINTS.iter().any(|p| {
        let at = |t: &str| {
            mounts
                .iter()
                .any(|m| m.target == Path::new(p) && m.fstype == t)
        };
        at("autofs") && !at("vfat")
    });
    if !pending {
        return mounts;
    }
    for p in ESP_POINTS {
        let _ = std::fs::read_dir(p);
    }
    fsutil::mounts()
}

/// The mounted EFI system partition, if any (`/efi`, `/boot`, `/boot/efi`).
pub fn esp_mount(mounts: &[Mount]) -> Option<PathBuf> {
    ESP_POINTS
        .iter()
        .find(|p| {
            mounts
                .iter()
                .any(|m| m.target == Path::new(p) && m.fstype == "vfat")
        })
        .map(PathBuf::from)
}

fn space(mount: &Path) -> Option<Space> {
    let (free, size) = fsutil::space(mount).ok()?;
    Some(Space {
        mount: mount.to_path_buf(),
        free,
        size,
    })
}

fn bootctl_list() -> Option<Vec<Entry>> {
    let f = Cmd::tool("bootctl")
        .ok()?
        .args(["list", "--json=short", "--no-pager"])
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())
        .ok()?;
    if !f.success() {
        return None;
    }
    parse_bootctl_list(&f.stdout_str()).ok()
}

/// Inspect the boot configuration (read-only, unprivileged).
pub fn inspect() -> BootInfo {
    let uefi = Path::new("/sys/firmware/efi").is_dir();
    let mounts = mounts_with_esp();
    let esp = esp_mount(&mounts);
    let boot_mounted = mounts.iter().any(|m| m.target == Path::new("/boot"));
    let mut notes = Vec::new();
    let loader_info = uefi.then(|| loader_var("LoaderInfo")).flatten();
    let grub_cfg = [
        "/boot/grub/grub.cfg",
        "/efi/grub/grub.cfg",
        "/boot/efi/grub/grub.cfg",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists());
    let loader = match (&loader_info, grub_cfg) {
        (Some(i), _) if i.starts_with("systemd-boot") => Loader::SystemdBoot,
        (Some(i), _) if i.to_ascii_lowercase().contains("grub") => Loader::Grub,
        (None, Some(_)) => Loader::Grub,
        _ => {
            if esp
                .as_ref()
                .is_some_and(|e| e.join("loader/loader.conf").exists())
            {
                Loader::SystemdBoot
            } else {
                Loader::Unknown
            }
        }
    };
    let mut info = BootInfo {
        uefi,
        loader,
        loader_version: loader_info,
        boot: if boot_mounted && esp.as_deref() != Some(Path::new("/boot")) {
            space(Path::new("/boot"))
        } else {
            None
        },
        esp: esp.as_deref().and_then(space),
        entries: Vec::new(),
        entries_detailed: false,
        default: None,
        timeout: None,
        kernels: Vec::new(),
        notes: Vec::new(),
    };
    let mut entries_known = false;
    match loader {
        Loader::SystemdBoot => {
            if let Some(list) = bootctl_list().filter(|l| !l.is_empty()) {
                info.entries = list;
                info.entries_detailed = true;
                entries_known = true;
            } else if let Some(ids) = loader_var("LoaderEntries") {
                let selected = loader_var("LoaderEntrySelected");
                info.entries = ids
                    .split('\0')
                    .filter(|s| !s.is_empty())
                    .map(|id| Entry {
                        id: id.to_string(),
                        selected: selected.as_deref() == Some(id),
                        ..Entry::default()
                    })
                    .collect();
                entries_known = !info.entries.is_empty();
                notes.push(
                    "The EFI system partition is not readable: entries are those systemd-boot \
                     reported at this boot, without titles (run as root for details)."
                        .into(),
                );
            }
            let conf = esp
                .as_ref()
                .and_then(|e| fsutil::read_capped(&e.join("loader/loader.conf"), 64 << 10).ok())
                .map(|t| parse_loader_conf(&t))
                .unwrap_or_default();
            // An EFI variable set with `bootctl set-default` wins over
            // loader.conf.
            info.default = loader_var("LoaderEntryDefault")
                .or_else(|| {
                    info.entries
                        .iter()
                        .find(|e| e.default)
                        .map(|e| e.id.clone())
                })
                .or_else(|| conf.get("default").cloned());
            info.timeout =
                loader_var("LoaderConfigTimeout").or_else(|| conf.get("timeout").cloned());
        }
        Loader::Grub => {
            match grub_cfg.map(|p| fsutil::read_capped(Path::new(p), 4 << 20)) {
                Some(Ok(text)) => {
                    let (entries, timeout) = parse_grub_cfg(&text);
                    info.entries = entries;
                    info.entries_detailed = true;
                    entries_known = true;
                    info.timeout = timeout;
                }
                _ => notes
                    .push("grub.cfg is not readable: run as root to list the menu entries.".into()),
            }
            let defaults = fsutil::read_capped(Path::new("/etc/default/grub"), 64 << 10)
                .map(|t| parse_assignments(&t))
                .unwrap_or_default();
            let saved = ["/boot/grub/grubenv", "/efi/grub/grubenv"]
                .iter()
                .find_map(|p| fsutil::read_capped(Path::new(p), 64 << 10).ok())
                .map(|t| parse_assignments(&t))
                .and_then(|a| a.get("saved_entry").cloned());
            info.default = match defaults.get("GRUB_DEFAULT").map(String::as_str) {
                Some("saved") => saved.or(Some("saved (none yet: the first entry)".into())),
                Some(v) => Some(v.to_string()),
                None => Some("0".into()),
            };
            if let Some(d) = &info.default
                && let Ok(i) = d.parse::<usize>()
                && let Some(e) = info.entries.get(i)
            {
                info.default = Some(format!("{i} ({})", e.id));
            }
            for e in &mut info.entries {
                e.default = info
                    .default
                    .as_deref()
                    .is_some_and(|d| d == e.id || d.ends_with(&format!("({})", e.id)));
            }
            if info.timeout.is_none() {
                info.timeout = defaults.get("GRUB_TIMEOUT").cloned();
            }
        }
        Loader::Unknown => {
            if uefi {
                notes.push("No systemd-boot or GRUB configuration was found.".into());
            }
        }
    }
    info.kernels = kernels(&info.entries, entries_known, info.entries_detailed);
    info.notes = notes;
    info
}

// ── changes ────────────────────────────────────────────────────────────────

/// Whether `s` is safe as one argument for a boot tool (no option syntax,
/// no control characters).
fn plain_arg(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.chars().any(char::is_control)
}

/// The step that makes `entry` the default.
pub fn set_default(info: &BootInfo, entry: &str) -> Result<Step> {
    if !plain_arg(entry) {
        bail!("invalid boot entry {entry:?}");
    }
    let known = info.entries.iter().any(|e| e.id == entry);
    match info.loader {
        Loader::SystemdBoot => {
            if !known && !entry.starts_with('@') && !info.entries.is_empty() {
                bail!(
                    "no boot entry {entry:?}; entries: {}",
                    info.entries
                        .iter()
                        .map(|e| e.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            Ok(Step::new(
                "Set the default boot entry (EFI variable, overrides loader.conf)",
                ["bootctl", "set-default", entry],
            )
            .root())
        }
        Loader::Grub => {
            let defaults = fsutil::read_capped(Path::new("/etc/default/grub"), 64 << 10)
                .map(|t| parse_assignments(&t))
                .unwrap_or_default();
            if defaults.get("GRUB_DEFAULT").map(String::as_str) != Some("saved") {
                bail!(
                    "GRUB chooses its default from GRUB_DEFAULT in /etc/default/grub, which is not \
                     \"saved\": set GRUB_DEFAULT=saved there and run \
                     `sudo grub-mkconfig -o /boot/grub/grub.cfg` once, then repeat this command"
                );
            }
            if !known && entry.parse::<usize>().is_err() && !info.entries.is_empty() {
                bail!("no GRUB menu entry {entry:?} (see `rot boot`)");
            }
            Ok(Step::new(
                "Set the default GRUB entry (grubenv)",
                ["grub-set-default", entry],
            )
            .root())
        }
        Loader::Unknown => bail!("no supported boot loader found (systemd-boot or GRUB)"),
    }
}

/// The step that sets the menu timeout in seconds.
pub fn set_timeout(info: &BootInfo, timeout: &str) -> Result<Step> {
    let valid = timeout.parse::<u32>().is_ok()
        || matches!(timeout, "menu-force" | "menu-hidden" | "menu-disabled");
    if !valid {
        bail!("invalid timeout {timeout:?}: seconds, or menu-force/menu-hidden/menu-disabled");
    }
    match info.loader {
        Loader::SystemdBoot => Ok(Step::new(
            "Set the boot menu timeout (EFI variable, overrides loader.conf)",
            ["bootctl", "set-timeout", timeout],
        )
        .root()),
        Loader::Grub => bail!(
            "GRUB's timeout is GRUB_TIMEOUT in /etc/default/grub: edit it, then run \
             `sudo grub-mkconfig -o /boot/grub/grub.cfg`"
        ),
        Loader::Unknown => bail!("no supported boot loader found (systemd-boot or GRUB)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efivars_decode() {
        let mut raw = vec![7, 0, 0, 0];
        for u in "systemd-boot 258\0".encode_utf16() {
            raw.extend(u.to_le_bytes());
        }
        assert_eq!(decode_efivar(&raw).as_deref(), Some("systemd-boot 258"));
        assert_eq!(decode_efivar(&[1, 2]), None);
        // An odd trailing byte is ignored, not a panic.
        assert_eq!(
            decode_efivar(&[0, 0, 0, 0, 65, 0, 66]).as_deref(),
            Some("A")
        );
    }

    #[test]
    fn bootctl_json() {
        let j = r#"[{"type":"type1","id":"rot-linux.conf","title":"Rot","showTitle":"Rot (linux)","linux":"/vmlinuz-linux","isDefault":true,"isSelected":true},
                    {"type":"type2","id":"arch-linux.efi","path":"/efi/EFI/Linux/arch-linux.efi","title":"Arch UKI"},
                    {"type":"auto","id":"auto-reboot-to-firmware-setup","title":"Reboot Into Firmware Interface"},
                    {"no":"id"}]"#;
        let e = parse_bootctl_list(j).unwrap();
        assert_eq!(e.len(), 3);
        assert!(e[0].default && e[0].selected);
        assert_eq!(e[0].title.as_deref(), Some("Rot (linux)"));
        assert!(entry_boots(&e[0], "linux"));
        assert!(!entry_boots(&e[0], "linux-lts"));
        assert!(entry_boots(&e[1], "linux"));
        assert!(!entry_boots(&e[2], "linux"));
        assert!(parse_bootctl_list("not json").is_err());
        assert!(parse_bootctl_list("{}").unwrap().is_empty());
    }

    #[test]
    fn ids_only_matching() {
        let id = |s: &str| Entry {
            id: s.into(),
            ..Entry::default()
        };
        assert!(entry_boots(&id("rot-linux.conf"), "linux"));
        assert!(entry_boots(&id("rot-linux-fallback.conf"), "linux"));
        assert!(!entry_boots(&id("rot-linux-lts.conf"), "linux"));
        assert!(entry_boots(&id("rot-linux-lts.conf"), "linux-lts"));
    }

    #[test]
    fn grub_menu() {
        let cfg = "set timeout=5\n\
            menuentry 'Arch Linux' --class arch $menuentry_id_option 'gnulinux-simple-x' {\n\
              linux /boot/vmlinuz-linux root=UUID=x rw\n\
              initrd /boot/initramfs-linux.img\n\
            }\n\
            submenu \"Advanced options for Arch Linux\" {\n\
              menuentry 'Arch Linux, with Linux linux-lts' {\n\
                linux\t/boot/vmlinuz-linux-lts root=x\n\
              }\n\
            }\n\
            menuentry 'UEFI Firmware Settings' { fwsetup }\n";
        let (e, t) = parse_grub_cfg(cfg);
        assert_eq!(t.as_deref(), Some("5"));
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].id, "Arch Linux");
        assert_eq!(e[0].linux.as_deref(), Some("/boot/vmlinuz-linux"));
        assert_eq!(
            e[1].id,
            "Advanced options for Arch Linux>Arch Linux, with Linux linux-lts"
        );
        assert!(entry_boots(&e[1], "linux-lts"));
        assert_eq!(e[2].id, "UEFI Firmware Settings");
        assert_eq!(e[2].linux, None);
        // Unbalanced or garbage input does not panic.
        let _ = parse_grub_cfg("}}}\nmenuentry '\nsubmenu {\n");
    }

    #[test]
    fn assignments_and_presets() {
        let preset = "# comment\nALL_kver=\"/boot/vmlinuz-linux\"\nPRESETS=('default' 'fallback')\n\
            default_image=\"/boot/initramfs-linux.img\"\n#fallback_image=\"x\"\nfallback_uki=\"/efi/EFI/Linux/arch-linux-fallback.efi\"\n";
        let (k, imgs) = preset_images(preset);
        assert_eq!(k.as_deref(), Some("/boot/vmlinuz-linux"));
        assert_eq!(
            imgs,
            [
                "/boot/initramfs-linux.img",
                "/efi/EFI/Linux/arch-linux-fallback.efi"
            ]
        );
        let a = parse_assignments("GRUB_DEFAULT=saved\nGRUB_TIMEOUT='3'\nbad key=1\n=x\n");
        assert_eq!(a.get("GRUB_DEFAULT").map(String::as_str), Some("saved"));
        assert_eq!(a.get("GRUB_TIMEOUT").map(String::as_str), Some("3"));
        assert_eq!(a.len(), 2);
        let c = parse_loader_conf("# x\ndefault rot-linux.conf\ntimeout 3\neditor no\n");
        assert_eq!(c.get("timeout").map(String::as_str), Some("3"));
    }

    #[test]
    fn changes_are_validated() {
        let mut info = BootInfo {
            uefi: true,
            loader: Loader::SystemdBoot,
            loader_version: None,
            esp: None,
            boot: None,
            entries: vec![Entry {
                id: "rot-linux.conf".into(),
                ..Entry::default()
            }],
            entries_detailed: true,
            default: None,
            timeout: None,
            kernels: vec![],
            notes: vec![],
        };
        assert_eq!(
            set_default(&info, "rot-linux.conf").unwrap().argv,
            ["bootctl", "set-default", "rot-linux.conf"]
        );
        assert!(set_default(&info, "nope.conf").is_err());
        assert!(set_default(&info, "--esp-path=/x").is_err());
        assert!(set_default(&info, "@saved").is_ok());
        assert_eq!(
            set_timeout(&info, "5").unwrap().argv,
            ["bootctl", "set-timeout", "5"]
        );
        assert!(set_timeout(&info, "-1").is_err());
        assert!(set_timeout(&info, "menu-force").is_ok());
        info.loader = Loader::Grub;
        assert!(set_timeout(&info, "5").is_err());
        info.loader = Loader::Unknown;
        assert!(set_default(&info, "x").is_err());
    }
}
