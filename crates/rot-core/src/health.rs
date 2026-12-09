//! System health: the checks behind `rot doctor` and the repairs behind
//! `rot repair` (and Settings' About page later), in one place.
//!
//! A check is read-only and unprivileged; it returns one [`Finding`] that
//! says what is wrong, what it causes and how to fix it. Where a fix is
//! safe, small and idempotent the finding carries it as [`Step`]s the front
//! end previews, confirms and runs; before running, the front end runs the
//! same check again ([`run_one`]) so a problem that went away is never
//! "repaired". Destructive or judgement-dependent remedies (removing
//! orphans, flashing firmware, editing pacman.conf) stay text.

use std::collections::BTreeSet;
use std::path::Path;

use rot_sys::cancel::CancelToken;
use rot_sys::fsutil;
use rot_sys::process::Cmd;
use serde::Serialize;

use crate::boot::{self, BootInfo, Loader};
use crate::catalog::Catalog;
use crate::hardware::Rules;
use crate::pacman::{self, LockState, Transaction};
use crate::service::{self, Manager};
use crate::step::Step;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Ok,
    Notice,
    Warning,
    Error,
}

/// A repair: what it does and the commands, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Fix {
    pub summary: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub check: &'static str,
    pub severity: Severity,
    pub problem: String,
    pub consequence: String,
    pub remedy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

fn ok(check: &'static str, what: impl Into<String>) -> Finding {
    Finding {
        check,
        severity: Severity::Ok,
        problem: what.into(),
        consequence: String::new(),
        remedy: String::new(),
        fix: None,
    }
}

fn bad(
    check: &'static str,
    severity: Severity,
    problem: impl Into<String>,
    consequence: &str,
    remedy: impl Into<String>,
) -> Finding {
    Finding {
        check,
        severity,
        problem: problem.into(),
        consequence: consequence.into(),
        remedy: remedy.into(),
        fix: None,
    }
}

impl Finding {
    fn with_fix(mut self, summary: &str, steps: Vec<Step>) -> Finding {
        self.fix = Some(Fix {
            summary: summary.into(),
            steps,
        });
        self
    }
}

/// What the caller knows that this crate cannot check itself.
pub struct Context {
    /// Result of validating every rot.toml layer (the appearance schema
    /// belongs to rot-theme, which rot-core does not link).
    pub config: Result<(), String>,
    /// Contact the network (repository reachability).
    pub online: bool,
}

/// Facts several checks share, gathered once.
struct Facts<'a> {
    cx: &'a Context,
    installed: BTreeSet<String>,
    catalog: Option<Catalog>,
    rules: Option<Rules>,
    boot: BootInfo,
    platform: &'static str,
    virtualized: bool,
    multilib: bool,
}

impl Facts<'_> {
    fn has(&self, p: &str) -> bool {
        self.installed.contains(p)
    }
}

type Check = fn(&Facts) -> Finding;

/// Every check, in the order findings are shown (and repairs run: the
/// database lock first, so later package repairs can work).
const CHECKS: &[(&str, Check)] = &[
    ("pacman-lock", check_db_lock),
    ("disk-space", check_disk_space),
    ("boot-space", check_boot_space),
    ("kernel", check_kernel_modules),
    ("initramfs", check_initramfs),
    ("boot-entries", check_boot_entries),
    ("keyring", check_keyring),
    ("multilib", check_multilib),
    ("microcode", check_microcode),
    ("firmware", check_firmware),
    ("graphics", check_graphics),
    ("services", check_failed_units),
    ("network", check_network),
    ("audio", check_audio),
    ("bluetooth", check_bluetooth),
    ("disks", check_disks),
    ("firmware-updates", check_fwupd),
    ("pacnew", check_pacnew),
    ("mirrorlist", check_mirrorlist),
    ("rot-repo", check_rot_repo),
    ("orphans", check_orphans),
    ("config", check_config),
];

/// The ids of every check.
pub fn check_ids() -> impl Iterator<Item = &'static str> {
    CHECKS.iter().map(|(id, _)| *id)
}

fn gather(cx: &Context) -> Facts<'_> {
    let cpu = fsutil::read_capped(Path::new("/proc/cpuinfo"), 1 << 20).unwrap_or_default();
    Facts {
        cx,
        installed: pacman::installed().unwrap_or_default(),
        catalog: Catalog::system().ok(),
        rules: Rules::system().ok(),
        boot: boot::inspect(),
        platform: rot_sys::hw::system::current_platform().map_or("pc", |p| p.id()),
        virtualized: cpu
            .lines()
            .any(|l| l.starts_with("flags") && l.split_whitespace().any(|f| f == "hypervisor"))
            || fsutil::read_attr("/sys/class/dmi/id/sys_vendor")
                .is_some_and(|v| v == "QEMU" || v.contains("VMware") || v == "innotek GmbH"),
        multilib: pacman::multilib_enabled(),
    }
}

/// Run every check (concurrently; the slowest one bounds the time).
pub fn run(cx: &Context) -> Vec<Finding> {
    let f = gather(cx);
    std::thread::scope(|s| {
        let handles: Vec<_> = CHECKS
            .iter()
            .map(|(id, c)| (id, s.spawn(|| c(&f))))
            .collect();
        handles
            .into_iter()
            .map(|(id, h)| {
                h.join()
                    .unwrap_or_else(|_| ok(id, "the check failed internally; skipped"))
            })
            .collect()
    })
}

/// Run one check again (before and after a repair). `None`: unknown id.
pub fn run_one(id: &str, cx: &Context) -> Option<Finding> {
    let (_, c) = CHECKS.iter().find(|(i, _)| *i == id)?;
    Some(c(&gather(cx)))
}

/// The most severe finding.
pub fn worst(findings: &[Finding]) -> Severity {
    findings
        .iter()
        .map(|f| f.severity)
        .max()
        .unwrap_or(Severity::Ok)
}

// ── packages ───────────────────────────────────────────────────────────────

fn check_db_lock(_: &Facts) -> Finding {
    let id = "pacman-lock";
    match pacman::lock_state() {
        LockState::Free => ok(id, "package database is not locked"),
        LockState::Held(by) => ok(id, format!("package database is in use by {by}")),
        LockState::Stale => bad(
            id,
            Severity::Error,
            format!(
                "{} exists but no package manager is running",
                pacman::DB_LOCK
            ),
            "every package operation fails until the stale lock is removed",
            format!("sudo rm {}", pacman::DB_LOCK),
        )
        .with_fix(
            "Remove the stale lock (checked again right before)",
            vec![
                Step::new(
                    "Remove the stale database lock",
                    ["rm", "-f", "--", pacman::DB_LOCK],
                )
                .root(),
            ],
        ),
    }
}

fn check_multilib(f: &Facts) -> Finding {
    let id = "multilib";
    let needs: Vec<&str> = f
        .catalog
        .iter()
        .flat_map(|c| &c.groups)
        .filter(|g| g.requires_multilib && g.repo_packages().any(|p| f.has(p)))
        .map(|g| g.id.as_str())
        .collect();
    if !needs.is_empty() && !f.multilib {
        bad(
            id,
            Severity::Error,
            format!(
                "groups {} need [multilib], which is disabled",
                needs.join(", ")
            ),
            "32-bit packages cannot be updated; upgrades will fail",
            "enable [multilib] in /etc/pacman.conf, then `rot update`",
        )
    } else {
        ok(id, "repository configuration matches installed packages")
    }
}

fn check_orphans(_: &Facts) -> Finding {
    let id = "orphans";
    match pacman::orphans() {
        Ok(o) if o.is_empty() => ok(id, "no orphaned packages"),
        Ok(o) => bad(
            id,
            Severity::Notice,
            format!("{} orphaned package(s)", o.len()),
            "they use disk space and receive updates nothing needs",
            "review with `rot orphans`, remove with `rot orphans --remove`",
        ),
        Err(e) => ok(id, format!("could not list orphans ({e})")),
    }
}

fn check_pacnew(_: &Facts) -> Finding {
    let id = "pacnew";
    // pacdiff's own list (files pacman's database knows as backup files),
    // so the check and the merge agree on what needs merging.
    let Some(out) = Cmd::tool("pacdiff").ok().and_then(|c| {
        c.arg("--output")
            .env("LC_ALL", "C")
            .capture(&CancelToken::new())
            .ok()
    }) else {
        return ok(id, "pacdiff not installed (pacman-contrib); not checked");
    };
    let mut v: Vec<String> = out
        .stdout_str()
        .lines()
        .filter(|l| l.starts_with('/'))
        .map(String::from)
        .collect();
    if v.is_empty() {
        return ok(id, "no unmerged .pacnew/.pacsave files");
    }
    v.sort();
    bad(
        id,
        Severity::Warning,
        format!(
            "{} unmerged configuration file(s): {}",
            v.len(),
            v.join(", ")
        ),
        "packages may be running with outdated configuration after upgrades",
        "merge them with `pacdiff --sudo` (pacman-contrib)",
    )
    .with_fix(
        "Review and merge each file with pacdiff (you choose per file)",
        vec![Step::new("Merge configuration files", ["pacdiff", "--sudo"]).interactive()],
    )
}

fn check_mirrorlist(_: &Facts) -> Finding {
    let id = "mirrorlist";
    const LIST: &str = "/etc/pacman.d/mirrorlist";
    let Some(age) = std::fs::metadata(LIST)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.elapsed().ok())
    else {
        return ok(id, "no mirrorlist (Arch Linux ARM or a custom setup)");
    };
    let days = age.as_secs() / 86_400;
    if days > 365 {
        bad(
            id,
            Severity::Notice,
            format!("{LIST} was last changed {days} days ago"),
            "mirrors that closed or fell behind make updates slow or fail",
            "pick current mirrors: `reflector --latest 20 --protocol https --sort rate` \
             (package reflector) or merge mirrorlist.pacnew",
        )
    } else {
        ok(id, format!("mirrorlist changed {days} days ago"))
    }
}

fn check_rot_repo(f: &Facts) -> Finding {
    let id = "rot-repo";
    let conf = fsutil::read_capped(Path::new("/etc/pacman.conf"), 1 << 20).unwrap_or_default();
    let Some(repo) = f
        .catalog
        .iter()
        .flat_map(|c| &c.repositories)
        .find(|r| r.id == "rot" && conf.lines().any(|l| l.trim() == "[rot]"))
    else {
        return ok(
            id,
            "the Rot repository is not configured (packages are local)",
        );
    };
    if !f.cx.online {
        return ok(id, "not checked (offline)");
    }
    let arch = std::env::consts::ARCH;
    for server in &repo.servers {
        let url = format!(
            "{}/rot.db",
            server.replace("$arch", arch).replace("$repo", "rot")
        );
        let reached = Cmd::tool("curl").ok().and_then(|c| {
            c.args([
                "-fsSIL",
                "--max-time",
                "5",
                "--proto",
                "=https",
                "-o",
                "/dev/null",
                "--",
                &url,
            ])
            .capture(&CancelToken::new())
            .ok()
        });
        if reached.is_some_and(|r| r.success()) {
            return ok(id, "the Rot repository is reachable");
        }
    }
    bad(
        id,
        Severity::Warning,
        "the Rot repository could not be reached",
        "Rot packages are not updated until it is reachable again",
        "check the network connection; `rot update` retries all servers",
    )
}

fn check_keyring(_: &Facts) -> Finding {
    let id = "keyring";
    const HOME: &str = "/etc/pacman.d/gnupg";
    let init = Step::new("Initialise pacman's keyring", ["pacman-key", "--init"]).root();
    let populate = Step::new("Load the distribution keys", ["pacman-key", "--populate"]).root();
    let has = |f: &str| Path::new(HOME).join(f).exists();
    if !has("trustdb.gpg") || !(has("pubring.gpg") || has("pubring.kbx")) {
        return bad(
            id,
            Severity::Error,
            "pacman's keyring is not initialised",
            "no package signature can be verified; every install and update fails",
            "sudo pacman-key --init && sudo pacman-key --populate",
        )
        .with_fix("Initialise and populate the keyring", vec![init, populate]);
    }
    // Trusted fingerprints from every installed keyring package.
    let mut trusted: Vec<(String, String)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/usr/share/pacman/keyrings") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(ring) = name.strip_suffix("-trusted") else {
                continue;
            };
            let text = fsutil::read_capped(&e.path(), 1 << 20).unwrap_or_default();
            for l in text.lines() {
                if let Some(fpr) = l.split(':').next().filter(|f| f.len() >= 40) {
                    trusted.push((ring.to_string(), fpr.to_ascii_uppercase()));
                }
            }
        }
    }
    let Some(listing) = Cmd::tool("gpg").ok().and_then(|c| {
        c.args([
            "--homedir",
            HOME,
            "--batch",
            "--no-auto-check-trustdb",
            "--lock-never",
            "--no-permission-warning",
            "--with-colons",
            "--list-keys",
        ])
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())
        .ok()
    }) else {
        return ok(id, "keyring initialised (gpg not available for details)");
    };
    let keys = parse_gpg_keys(&listing.stdout_str());
    let now = crate::fmt::now();
    let mut missing = Vec::new();
    let mut expired = Vec::new();
    let mut soon = Vec::new();
    for (ring, fpr) in &trusted {
        match keys.iter().find(|k| &k.fpr == fpr) {
            None => missing.push(format!("{ring} {}", &fpr[fpr.len() - 16..])),
            Some(k) if k.validity == 'e' || k.expires.is_some_and(|t| t <= now) => {
                expired.push(format!("{ring} {}", &fpr[fpr.len() - 16..]));
            }
            Some(k) if k.expires.is_some_and(|t| t - now < 30 * 86_400) => {
                soon.push(format!("{ring} {}", &fpr[fpr.len() - 16..]));
            }
            _ => {}
        }
    }
    if !missing.is_empty() {
        bad(
            id,
            Severity::Error,
            format!(
                "trusted keys missing from pacman's keyring: {}",
                missing.join(", ")
            ),
            "packages signed by them are refused",
            "sudo pacman-key --populate",
        )
        .with_fix(
            "Load the distribution keys into pacman's keyring",
            vec![populate],
        )
    } else if !expired.is_empty() {
        bad(
            id,
            Severity::Error,
            format!("expired master keys: {}", expired.join(", ")),
            "packages signed under them may be refused",
            "`rot update` installs the current keyring package (it is upgraded first), \
             then `sudo pacman-key --populate`",
        )
        .with_fix(
            "Reload the keys from the installed keyring packages",
            vec![populate],
        )
    } else if !soon.is_empty() {
        bad(
            id,
            Severity::Notice,
            format!("master keys expiring within 30 days: {}", soon.join(", ")),
            "updates will fail once they expire unless the keyring package is updated",
            "keep the system updated (`rot update`)",
        )
    } else {
        ok(
            id,
            format!("pacman keyring valid ({} trusted keys)", trusted.len()),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
struct GpgKey {
    fpr: String,
    validity: char,
    expires: Option<i64>,
}

/// Primary keys from `gpg --with-colons --list-keys`.
fn parse_gpg_keys(out: &str) -> Vec<GpgKey> {
    let mut keys: Vec<GpgKey> = Vec::new();
    let mut pending: Option<(char, Option<i64>)> = None;
    for l in out.lines() {
        let f: Vec<&str> = l.split(':').collect();
        match f.first() {
            Some(&"pub") => {
                let validity = f.get(1).and_then(|v| v.chars().next()).unwrap_or('-');
                let expires = f.get(6).and_then(|e| e.parse().ok());
                pending = Some((validity, expires));
            }
            Some(&"fpr") => {
                if let (Some((validity, expires)), Some(fpr)) = (pending.take(), f.get(9)) {
                    keys.push(GpgKey {
                        fpr: fpr.to_ascii_uppercase(),
                        validity,
                        expires,
                    });
                }
            }
            Some(&"sub") => pending = None,
            _ => {}
        }
    }
    keys
}

// ── storage and boot ───────────────────────────────────────────────────────

fn check_disk_space(_: &Facts) -> Finding {
    let id = "disk-space";
    let Ok(free) = fsutil::free_bytes(Path::new("/")) else {
        return ok(id, "could not read root filesystem usage");
    };
    let fix = || {
        let mut steps = Vec::new();
        if let Ok(s) = (Transaction::CleanCache { keep: 2 })
            .step("Keep the two newest cached versions of each package")
        {
            steps.push(s);
        }
        steps.push(
            Step::new(
                "Shrink the journal to 200 MiB",
                ["journalctl", "--vacuum-size=200M"],
            )
            .root(),
        );
        steps
    };
    let gib = 1u64 << 30;
    if free < 2 * gib {
        bad(
            id,
            Severity::Error,
            format!("only {} free on /", crate::fmt::bytes(free)),
            "upgrades can fail half-way and leave the system unbootable",
            "free space: `rot clean`, `rot orphans --remove`, `journalctl --vacuum-size=200M`",
        )
        .with_fix("Clean the package cache and the journal", fix())
    } else if free < 8 * gib {
        bad(
            id,
            Severity::Warning,
            format!("{} free on /", crate::fmt::bytes(free)),
            "large upgrades may not fit",
            "free space with `rot clean` before the next upgrade",
        )
        .with_fix("Clean the package cache and the journal", fix())
    } else {
        ok(id, format!("{} free on /", crate::fmt::bytes(free)))
    }
}

fn check_boot_space(f: &Facts) -> Finding {
    let id = "boot-space";
    let low: Vec<String> = f
        .boot
        .esp
        .iter()
        .chain(&f.boot.boot)
        .filter(|s| s.free < 32 << 20)
        .map(|s| {
            format!(
                "{} has {} free",
                s.mount.display(),
                crate::fmt::bytes(s.free)
            )
        })
        .collect();
    let Some(first) = f.boot.esp.as_ref().or(f.boot.boot.as_ref()) else {
        return ok(id, "no separate boot or EFI system partition");
    };
    if low.is_empty() {
        ok(
            id,
            format!(
                "{} free on {}",
                crate::fmt::bytes(first.free),
                first.mount.display()
            ),
        )
    } else {
        bad(
            id,
            Severity::Warning,
            low.join("; "),
            "the next kernel or initramfs may not fit, leaving an unbootable entry",
            "remove kernels you do not use (`rot remove linux-zen`), or fallback images from \
             /etc/mkinitcpio.d/*.preset (PRESETS=('default'))",
        )
    }
}

fn check_kernel_modules(_: &Facts) -> Finding {
    let id = "kernel";
    let running = fsutil::read_attr("/proc/sys/kernel/osrelease").unwrap_or_default();
    if running.is_empty() || Path::new("/usr/lib/modules").join(&running).is_dir() {
        ok(id, "running kernel's modules are present")
    } else {
        bad(
            id,
            Severity::Warning,
            format!("modules for the running kernel {running} are gone (kernel upgraded)"),
            "new hardware, filesystems and USB devices may fail until reboot",
            "reboot into the upgraded kernel",
        )
    }
}

fn mkinitcpio_step() -> Step {
    Step::new(
        "Rebuild every initramfs (mkinitcpio -P)",
        ["mkinitcpio", "-P"],
    )
    .root()
}

fn check_initramfs(f: &Facts) -> Finding {
    let id = "initramfs";
    let mut missing = Vec::new();
    let mut stale = Vec::new();
    for k in &f.boot.kernels {
        if let Some(m) = &k.missing {
            missing.extend(m.iter().map(|p| format!("{} ({})", p, k.pkgbase)));
        }
        stale.extend(k.stale.iter().cloned());
    }
    // A missing kernel image is copied by the kernel package's install
    // hook, not by mkinitcpio: that needs a reinstall, not a rebuild.
    let images_only = missing.iter().all(|m| !m.contains("vmlinuz"));
    if !missing.is_empty() {
        let f = bad(
            id,
            Severity::Error,
            format!("boot images missing: {}", missing.join(", ")),
            "the affected kernels cannot boot",
            if images_only {
                "sudo mkinitcpio -P"
            } else {
                "reinstall the kernel with the next `rot update`, or `sudo pacman -S <kernel>` \
                 when the system is up to date"
            },
        );
        if images_only {
            f.with_fix("Rebuild the initramfs images", vec![mkinitcpio_step()])
        } else {
            f
        }
    } else if !stale.is_empty() {
        bad(
            id,
            Severity::Warning,
            format!("initramfs older than its kernel: {}", stale.join(", ")),
            "the kernel may boot with modules or microcode from the previous version",
            "sudo mkinitcpio -P",
        )
        .with_fix("Rebuild the initramfs images", vec![mkinitcpio_step()])
    } else if f.boot.kernels.is_empty() {
        ok(id, "no mkinitcpio kernels installed")
    } else {
        ok(id, "every kernel has its boot images")
    }
}

fn check_boot_entries(f: &Facts) -> Finding {
    let id = "boot-entries";
    if f.boot.loader == Loader::Unknown {
        return ok(id, "boot loader not recognised; entries not checked");
    }
    let without: Vec<&str> = f
        .boot
        .kernels
        .iter()
        .filter(|k| k.in_entries == Some(false))
        .map(|k| k.pkgbase.as_str())
        .collect();
    if without.is_empty() {
        return ok(
            id,
            format!(
                "{} entries cover the installed kernels",
                f.boot.loader.name()
            ),
        );
    }
    let finding = bad(
        id,
        Severity::Warning,
        format!("no boot entry starts: {}", without.join(", ")),
        "these kernels are installed and updated but never booted",
        match f.boot.loader {
            Loader::Grub => "sudo grub-mkconfig -o /boot/grub/grub.cfg".to_string(),
            _ => {
                "add a loader entry in /boot/loader/entries/ (see `rot boot`), or remove the kernel"
                    .to_string()
            }
        },
    );
    if f.boot.loader == Loader::Grub && Path::new("/boot/grub/grub.cfg").exists() {
        finding.with_fix(
            "Regenerate the GRUB menu",
            vec![
                Step::new(
                    "Regenerate grub.cfg",
                    ["grub-mkconfig", "-o", "/boot/grub/grub.cfg"],
                )
                .root(),
            ],
        )
    } else {
        finding
    }
}

fn check_disks(_: &Facts) -> Finding {
    let id = "disks";
    if rot_sys::tools::find("smartctl").is_none() {
        return ok(id, "disk health not checked (install smartmontools)");
    }
    if !rot_sys::tools::is_root() {
        return ok(id, "disk health needs root: `sudo rot doctor` includes it");
    }
    let mut failing = Vec::new();
    let mut checked = 0;
    let Ok(rd) = std::fs::read_dir("/sys/block") else {
        return ok(id, "no disks found");
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if ["loop", "ram", "zram", "dm-", "sr", "md", "nbd", "fd"]
            .iter()
            .any(|p| name.starts_with(p))
        {
            continue;
        }
        let dev = format!("/dev/{name}");
        let Some(out) = Cmd::tool("smartctl").ok().and_then(|c| {
            c.args(["-H", "-j", "--", &dev])
                .capture(&CancelToken::new())
                .ok()
        }) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
            continue;
        };
        if let Some(passed) = v.pointer("/smart_status/passed").and_then(|p| p.as_bool()) {
            checked += 1;
            if !passed {
                failing.push(dev);
            }
        }
    }
    if failing.is_empty() {
        ok(id, format!("SMART health passed on {} disk(s)", checked))
    } else {
        bad(
            id,
            Severity::Error,
            format!("SMART reports failing disks: {}", failing.join(", ")),
            "the disk may fail at any time and take its data with it",
            "back up now (`rot backup now`) and replace the disk; details: `sudo smartctl -a <disk>`",
        )
    }
}

// ── hardware ───────────────────────────────────────────────────────────────

fn check_microcode(f: &Facts) -> Finding {
    let id = "microcode";
    let cpu = fsutil::read_capped(Path::new("/proc/cpuinfo"), 1 << 20).unwrap_or_default();
    let want = if f.virtualized {
        None
    } else if cpu.contains("GenuineIntel") {
        Some("intel-ucode")
    } else if cpu.contains("AuthenticAMD") {
        Some("amd-ucode")
    } else {
        None
    };
    match want {
        Some(p) if !f.has(p) => {
            let mut steps = Vec::new();
            if let Ok(s) = Transaction::Install(vec![p.to_string()]).step("Install the microcode") {
                steps.push(s);
            }
            // mkinitcpio's microcode hook puts it into the initramfs;
            // GRUB adds its own initrd line when the menu is regenerated.
            steps.push(mkinitcpio_step());
            if f.boot.loader == Loader::Grub {
                steps.push(
                    Step::new(
                        "Regenerate grub.cfg",
                        ["grub-mkconfig", "-o", "/boot/grub/grub.cfg"],
                    )
                    .root(),
                );
            }
            bad(
                id,
                Severity::Warning,
                format!("{p} is not installed"),
                "the CPU runs without current microcode security and stability fixes",
                format!("rot add {p}, then rebuild the initramfs"),
            )
            .with_fix("Install the microcode and rebuild the boot images", steps)
        }
        Some(p) => ok(id, format!("{p} installed")),
        None => ok(id, "not applicable (virtual machine or non-x86 CPU)"),
    }
}

fn check_firmware(f: &Facts) -> Finding {
    let id = "firmware";
    if f.virtualized || f.platform == "apple-silicon" {
        return ok(id, "not applicable (virtual machine or Asahi firmware)");
    }
    let any = f
        .installed
        .iter()
        .any(|p| p == "linux-firmware" || p.starts_with("linux-firmware-"));
    if any {
        return ok(id, "linux-firmware installed");
    }
    let step = Transaction::Install(vec!["linux-firmware".into()]).step("Install linux-firmware");
    let finding = bad(
        id,
        Severity::Warning,
        "no linux-firmware package is installed",
        "Wi-Fi, GPUs, Bluetooth and other devices that need firmware do not work",
        "rot add linux-firmware",
    );
    match step {
        Ok(s) => finding.with_fix("Install linux-firmware", vec![s, mkinitcpio_step()]),
        Err(_) => finding,
    }
}

fn check_graphics(f: &Facts) -> Finding {
    let id = "graphics";
    let (Some(rules), Some(catalog)) = (&f.rules, &f.catalog) else {
        return ok(id, "hardware rules or catalog not available");
    };
    let gpus = rot_sys::hw::devices::gpus(&CancelToken::new());
    if gpus.is_empty() {
        return ok(id, "no PCI graphics device (Apple Silicon or headless)");
    }
    // Only the GPU rules: laptop and hybrid groups are suggestions.
    let gpu_groups: BTreeSet<&String> = gpus
        .iter()
        .filter_map(|g| rules.gpu_rule(g.vendor_id, g.device_id))
        .flat_map(|r| {
            r.groups.iter().chain(if f.multilib {
                &r.multilib_groups[..]
            } else {
                &[]
            })
        })
        .collect();
    let wanted: Vec<String> = gpu_groups
        .iter()
        .filter_map(|g| catalog.group(g))
        .filter(|g| g.available_on(f.platform))
        .flat_map(|g| {
            g.repo_packages()
                .filter(|p| g.package_on(p, f.platform))
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .filter(|p| !f.has(p))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let missing = if wanted.is_empty() {
        wanted
    } else {
        pacman::unsatisfied(&wanted).unwrap_or(wanted)
    };
    let unbound: Vec<String> = gpus
        .iter()
        .filter(|g| g.driver.is_none())
        .map(|g| g.label())
        .collect();
    if !missing.is_empty() {
        // With a kernel driver bound to every GPU the display works; the
        // packages are what Rot recommends (another kernel variant of the
        // driver may be installed instead).
        let severity = if unbound.is_empty() {
            Severity::Notice
        } else {
            Severity::Warning
        };
        let finding = bad(
            id,
            severity,
            format!(
                "recommended graphics packages for this GPU are not installed: {}",
                missing.join(" ")
            ),
            "hardware acceleration, Vulkan or video decoding may be incomplete",
            format!("rot add {}", missing.join(" ")),
        );
        let mut steps = Vec::new();
        // Kernel modules (NVIDIA) go into the initramfs (kms hook).
        let modules = missing.iter().any(|p| p.starts_with("nvidia"));
        if let Ok(s) = Transaction::Install(missing).step("Install the graphics packages") {
            steps.push(s);
            if modules {
                steps.push(mkinitcpio_step());
            }
        }
        return finding.with_fix("Install the recommended graphics packages", steps);
    }
    if !unbound.is_empty() {
        return bad(
            id,
            Severity::Warning,
            format!("no kernel driver is bound to: {}", unbound.join(", ")),
            "the display runs unaccelerated (or not at all) on this GPU",
            "reboot after driver installs; otherwise see `rot logs --kernel --priority err`",
        );
    }
    ok(
        id,
        gpus.iter()
            .map(|g| {
                format!(
                    "{} [{}]",
                    g.short_name(),
                    g.driver.as_deref().unwrap_or("?")
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
    )
}

// ── services ───────────────────────────────────────────────────────────────

fn check_failed_units(_: &Facts) -> Finding {
    let id = "services";
    let system = service::failed(Manager::System);
    let user = service::failed(Manager::User);
    if system.is_empty() && user.is_empty() {
        return ok(id, "no failed systemd units");
    }
    let mut steps = Vec::new();
    if !system.is_empty() {
        let mut a = vec!["systemctl".to_string(), "restart".into(), "--".into()];
        a.extend(system.iter().cloned());
        steps.push(Step::new("Restart the failed system units", a).root());
    }
    if !user.is_empty() {
        let mut a = vec![
            "systemctl".to_string(),
            "--user".into(),
            "restart".into(),
            "--".into(),
        ];
        a.extend(user.iter().cloned());
        steps.push(Step::new("Restart the failed user units", a));
    }
    let all: Vec<String> = system
        .iter()
        .cloned()
        .chain(user.iter().map(|u| format!("{u} (user)")))
        .collect();
    let first = system.first().or(user.first()).cloned().unwrap_or_default();
    bad(
        id,
        Severity::Warning,
        format!("failed units: {}", all.join(" ")),
        "the services they provide are not running",
        format!("inspect with `rot logs --unit {first}` and `systemctl status {first}`"),
    )
    .with_fix(
        "Restart the failed units (they may fail again: read their logs)",
        steps,
    )
}

fn enable_step(what: &str, units: &[&str], user: bool) -> Step {
    let mut a = vec!["systemctl".to_string()];
    if user {
        a.push("--user".into());
    }
    a.extend(["enable".into(), "--now".into(), "--".into()]);
    a.extend(units.iter().map(|u| u.to_string()));
    let s = Step::new(what, a);
    if user { s } else { s.root() }
}

fn check_network(f: &Facts) -> Finding {
    let id = "network";
    let managers: Vec<&str> = [
        ("NetworkManager.service", "networkmanager"),
        ("systemd-networkd.service", "systemd"),
        ("connman.service", "connman"),
    ]
    .into_iter()
    .filter(|(u, p)| f.has(p) && service::is_enabled(Manager::System, u))
    .map(|(u, _)| u)
    .collect();
    if managers.len() > 1 {
        return bad(
            id,
            Severity::Notice,
            format!(
                "several network managers are enabled: {}",
                managers.join(", ")
            ),
            "unless each is limited to its own interfaces, they fight over them and connections drop",
            format!(
                "keep one: e.g. `sudo systemctl disable --now {}`",
                managers.get(1..).unwrap_or_default().join(" ")
            ),
        );
    }
    if f.has("networkmanager") && managers.is_empty() {
        return bad(
            id,
            Severity::Warning,
            "NetworkManager is installed but not enabled",
            "no network connection is brought up at boot",
            "sudo systemctl enable --now NetworkManager.service",
        )
        .with_fix(
            "Enable NetworkManager",
            vec![enable_step(
                "Enable and start NetworkManager",
                &["NetworkManager.service"],
                false,
            )],
        );
    }
    match managers.first() {
        Some(m) if !service::is_active(Manager::System, m) => bad(
            id,
            Severity::Warning,
            format!("{m} is enabled but not running"),
            "network connections are not managed",
            format!("rot logs --unit {m}"),
        ),
        Some(m) => ok(id, format!("{m} running")),
        None => ok(id, "no network manager (static or manual configuration)"),
    }
}

fn check_audio(f: &Facts) -> Finding {
    let id = "audio";
    if !f.has("pipewire") {
        return ok(id, "PipeWire not installed");
    }
    if !f.has("wireplumber") {
        let finding = bad(
            id,
            Severity::Warning,
            "PipeWire is installed without a session manager",
            "no audio devices are set up; sound does not work",
            "rot add wireplumber",
        );
        return match Transaction::Install(vec!["wireplumber".into()]).step("Install WirePlumber") {
            Ok(s) => finding.with_fix("Install WirePlumber", vec![s]),
            Err(_) => finding,
        };
    }
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        return ok(id, "PipeWire installed (no user session to check)");
    }
    let units = ["pipewire.socket", "wireplumber.service"];
    let disabled: Vec<&str> = units
        .into_iter()
        .filter(|u| !service::is_enabled(Manager::User, u))
        .collect();
    if disabled.is_empty() {
        ok(id, "PipeWire and WirePlumber enabled")
    } else {
        bad(
            id,
            Severity::Warning,
            format!("user units disabled: {}", disabled.join(" ")),
            "sound does not start with the session",
            format!("systemctl --user enable --now {}", disabled.join(" ")),
        )
        .with_fix(
            "Enable the PipeWire user units",
            vec![enable_step("Enable the audio services", &disabled, true)],
        )
    }
}

fn check_bluetooth(f: &Facts) -> Finding {
    let id = "bluetooth";
    let adapters = rot_sys::hw::devices::bluetooth();
    if adapters.is_empty() {
        return ok(id, "no Bluetooth adapter");
    }
    if !f.has("bluez") {
        let finding = bad(
            id,
            Severity::Notice,
            format!(
                "Bluetooth adapter {} found but BlueZ is not installed",
                adapters.join(", ")
            ),
            "Bluetooth devices cannot be used",
            "rot group add bluetooth",
        );
        return match Transaction::Install(vec!["bluez".into(), "bluez-utils".into()])
            .step("Install BlueZ")
        {
            Ok(s) => finding.with_fix(
                "Install and enable BlueZ",
                vec![
                    s,
                    enable_step("Enable Bluetooth", &["bluetooth.service"], false),
                ],
            ),
            Err(_) => finding,
        };
    }
    if service::is_enabled(Manager::System, "bluetooth.service") {
        ok(id, "Bluetooth service enabled")
    } else {
        bad(
            id,
            Severity::Notice,
            "bluetooth.service is not enabled",
            "Bluetooth devices do not connect",
            "sudo systemctl enable --now bluetooth.service",
        )
        .with_fix(
            "Enable Bluetooth",
            vec![enable_step(
                "Enable and start Bluetooth",
                &["bluetooth.service"],
                false,
            )],
        )
    }
}

fn check_fwupd(_: &Facts) -> Finding {
    let id = "firmware-updates";
    let Some(out) = Cmd::tool("fwupdmgr").ok().and_then(|c| {
        c.args([
            "get-updates",
            "--json",
            "--no-unreported-check",
            "--no-metadata-check",
        ])
        .env("LC_ALL", "C")
        .capture(&CancelToken::new())
        .ok()
    }) else {
        return ok(id, "fwupd not installed (rot group add firmware-updates)");
    };
    let devices = parse_fwupd_updates(&out.stdout_str());
    if devices.is_empty() {
        ok(
            id,
            "no firmware updates known (fwupdmgr refresh updates the list)",
        )
    } else {
        bad(
            id,
            Severity::Notice,
            format!("firmware updates available: {}", devices.join(", ")),
            "devices miss vendor fixes until updated",
            "review and apply with `fwupdmgr update` (keep the machine on mains power)",
        )
    }
}

/// Device names with releases in `fwupdmgr get-updates --json`.
fn parse_fwupd_updates(json: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    v.get("Devices")
        .and_then(|d| d.as_array())
        .map(|ds| {
            ds.iter()
                .filter(|d| {
                    d.get("Releases")
                        .and_then(|r| r.as_array())
                        .is_some_and(|r| !r.is_empty())
                })
                .filter_map(|d| d.get("Name").and_then(|n| n.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn check_config(f: &Facts) -> Finding {
    let id = "config";
    match &f.cx.config {
        Ok(()) => ok(id, "rot.toml layers are valid"),
        Err(e) => bad(
            id,
            Severity::Error,
            e.clone(),
            "Rot components keep their last valid configuration and ignore your changes",
            "fix the reported keys, or `rot config reset <key>`",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_check_has_a_unique_id() {
        let ids: BTreeSet<&str> = check_ids().collect();
        assert_eq!(ids.len(), CHECKS.len());
    }

    #[test]
    fn gpg_colons() {
        let out = "tru::1:1:1:3:1:5\n\
            pub:f:4096:1:AAAA:1500000000:1600000000::f:::scSC:\n\
            fpr:::::::::0123456789ABCDEF0123456789ABCDEF01234567:\n\
            sub:f:4096:1:BBBB:1::::::e:\n\
            fpr:::::::::FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF:\n\
            pub:e:4096:1:CCCC:1::::::scSC:\n\
            fpr:::::::::abcdefabcdefabcdefabcdefabcdefabcdefabcd:\n\
            garbage\n";
        let k = parse_gpg_keys(out);
        assert_eq!(k.len(), 2, "subkey fingerprints are not primary keys");
        assert_eq!(k[0].expires, Some(1_600_000_000));
        assert_eq!(k[1].validity, 'e');
        assert_eq!(k[1].fpr, "ABCDEFABCDEFABCDEFABCDEFABCDEFABCDEFABCD");
    }

    #[test]
    fn fwupd_json() {
        let j = r#"{"Devices":[{"Name":"System Firmware","Releases":[{"Version":"2"}]},{"Name":"Disk","Releases":[]},{"Releases":[{}]}]}"#;
        assert_eq!(parse_fwupd_updates(j), ["System Firmware"]);
        assert!(parse_fwupd_updates("").is_empty());
    }

    #[test]
    fn severities_order() {
        assert!(Severity::Error > Severity::Warning && Severity::Warning > Severity::Notice);
        assert_eq!(worst(&[]), Severity::Ok);
    }

    #[test]
    fn steps_are_well_formed() {
        let s = enable_step("x", &["bluetooth.service"], false);
        assert!(s.root);
        assert_eq!(
            s.argv,
            ["systemctl", "enable", "--now", "--", "bluetooth.service"]
        );
        assert!(!enable_step("x", &["a"], true).root);
    }
}
