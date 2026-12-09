//! `rot doctor`: read-only diagnostics. Each finding states the problem,
//! its consequence and the remedy. Nothing here changes the system.

use std::path::Path;

use anyhow::Result;
use rot_core::catalog::Catalog;
use rot_core::pacman;
use serde::Serialize;

use crate::emit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Ok,
    Notice,
    Warning,
    Error,
}

#[derive(Serialize)]
pub struct Finding {
    pub check: &'static str,
    pub severity: Severity,
    pub problem: String,
    pub consequence: String,
    pub remedy: String,
}

fn ok(check: &'static str, what: impl Into<String>) -> Finding {
    Finding {
        check,
        severity: Severity::Ok,
        problem: what.into(),
        consequence: String::new(),
        remedy: String::new(),
    }
}

fn bad(
    check: &'static str,
    severity: Severity,
    problem: String,
    consequence: &str,
    remedy: String,
) -> Finding {
    Finding {
        check,
        severity,
        problem,
        consequence: consequence.into(),
        remedy,
    }
}

fn pacman_running() -> bool {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            std::fs::read_to_string(e.path().join("comm"))
                .is_ok_and(|c| matches!(c.trim(), "pacman" | "paru" | "yay"))
        })
}

fn check_db_lock() -> Finding {
    const LCK: &str = "/var/lib/pacman/db.lck";
    if Path::new(LCK).exists() && !pacman_running() {
        bad(
            "pacman-lock",
            Severity::Error,
            format!("{LCK} exists but no package manager is running"),
            "every package operation fails until the stale lock is removed",
            format!("confirm no update is running, then: sudo rm {LCK}"),
        )
    } else {
        ok("pacman-lock", "package database is not locked")
    }
}

fn pacnew_files(dir: &Path, out: &mut Vec<String>, depth: u8) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && depth < 6 {
            pacnew_files(&p, out, depth + 1);
        } else if ft.is_file()
            && p.extension()
                .is_some_and(|x| x == "pacnew" || x == "pacsave")
        {
            out.push(p.display().to_string());
        }
    }
}

fn check_pacnew() -> Finding {
    let mut v = Vec::new();
    pacnew_files(Path::new("/etc"), &mut v, 0);
    if v.is_empty() {
        ok("pacnew", "no unmerged .pacnew/.pacsave files")
    } else {
        v.sort();
        bad(
            "pacnew",
            Severity::Warning,
            format!(
                "{} unmerged configuration file(s): {}",
                v.len(),
                v.join(", ")
            ),
            "packages may be running with outdated configuration after upgrades",
            "review and merge them with `sudo pacdiff` (pacman-contrib)".into(),
        )
    }
}

fn check_failed_units() -> Finding {
    let f = crate::sys::failed_units();
    if f.is_empty() {
        ok("services", "no failed systemd units")
    } else {
        bad(
            "services",
            Severity::Warning,
            format!("failed units: {}", f.join(" ")),
            "the services they provide are not running",
            format!(
                "inspect with `rot logs -u {}` and `systemctl status {}`",
                f[0], f[0]
            ),
        )
    }
}

fn check_orphans() -> Result<Finding> {
    let o = pacman::orphans()?;
    Ok(if o.is_empty() {
        ok("orphans", "no orphaned packages")
    } else {
        bad(
            "orphans",
            Severity::Notice,
            format!("{} orphaned package(s)", o.len()),
            "they use disk space and receive updates nothing needs",
            "review with `rot orphans`, remove with `rot orphans --remove`".into(),
        )
    })
}

fn check_disk_space() -> Finding {
    let Ok(free) = rot_sys::fsutil::free_bytes(Path::new("/")) else {
        return ok("disk-space", "could not read root filesystem usage");
    };
    let gib = free as f64 / f64::from(1u32 << 30);
    if gib < 2.0 {
        bad(
            "disk-space",
            Severity::Error,
            format!("only {gib:.1} GiB free on /"),
            "upgrades can fail half-way and leave the system unbootable",
            "free space: `rot clean`, `rot orphans --remove`, `journalctl --vacuum-size=200M`"
                .into(),
        )
    } else if gib < 8.0 {
        bad(
            "disk-space",
            Severity::Warning,
            format!("{gib:.1} GiB free on /"),
            "large upgrades may not fit",
            "free space with `rot clean` before the next upgrade".into(),
        )
    } else {
        ok("disk-space", format!("{gib:.0} GiB free on /"))
    }
}

fn check_microcode(installed: &std::collections::BTreeSet<String>) -> Finding {
    let cpu = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    // Inside a virtual machine the host loads microcode.
    let virtualized = cpu
        .lines()
        .any(|l| l.starts_with("flags") && l.split_whitespace().any(|f| f == "hypervisor"));
    let want = if virtualized {
        None
    } else if cpu.contains("GenuineIntel") {
        Some("intel-ucode")
    } else if cpu.contains("AuthenticAMD") {
        Some("amd-ucode")
    } else {
        None
    };
    match want {
        Some(p) if !installed.contains(p) => bad(
            "microcode",
            Severity::Warning,
            format!("{p} is not installed"),
            "the CPU runs without current microcode security and stability fixes",
            format!("rot add {p}, then regenerate the boot configuration"),
        ),
        Some(p) => ok("microcode", format!("{p} installed")),
        None => ok(
            "microcode",
            "not applicable (virtual machine or non-x86 CPU)",
        ),
    }
}

fn check_multilib(catalog: &Catalog, installed: &std::collections::BTreeSet<String>) -> Finding {
    let needs: Vec<&str> = catalog
        .groups
        .iter()
        .filter(|g| g.requires_multilib && g.repo_packages().any(|p| installed.contains(p)))
        .map(|g| g.id.as_str())
        .collect();
    if !needs.is_empty() && !crate::pkg::multilib_enabled() {
        bad(
            "multilib",
            Severity::Error,
            format!(
                "groups {} need [multilib], which is disabled",
                needs.join(", ")
            ),
            "32-bit packages cannot be updated; upgrades will fail",
            "enable [multilib] in /etc/pacman.conf, then `rot update`".into(),
        )
    } else {
        ok(
            "multilib",
            "repository configuration matches installed packages",
        )
    }
}

fn check_config() -> Finding {
    match crate::sys::load_config() {
        Ok(_) => ok("config", "rot.toml layers are valid"),
        Err(e) => bad(
            "config",
            Severity::Error,
            format!("{e:#}"),
            "Rot components keep their last valid configuration and ignore your changes",
            "fix the reported keys, or `rot config reset <key>`".into(),
        ),
    }
}

fn check_kernel_modules() -> Finding {
    let running = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let running = running.trim();
    if running.is_empty() || Path::new("/usr/lib/modules").join(running).is_dir() {
        ok("kernel", "running kernel's modules are present")
    } else {
        bad(
            "kernel",
            Severity::Warning,
            format!("modules for the running kernel {running} are gone"),
            "new hardware, filesystems and USB devices may fail until reboot",
            "reboot into the upgraded kernel".into(),
        )
    }
}

pub fn run(json: bool) -> Result<()> {
    let catalog = Catalog::system()?;
    let installed = pacman::installed()?;
    let findings = vec![
        check_db_lock(),
        check_disk_space(),
        check_kernel_modules(),
        check_multilib(&catalog, &installed),
        check_microcode(&installed),
        check_failed_units(),
        check_pacnew(),
        check_orphans()?,
        check_config(),
    ];
    let worst = findings
        .iter()
        .map(|f| f.severity)
        .max()
        .unwrap_or(Severity::Ok);
    emit(json, &findings, |fs| {
        for f in fs {
            let tag = match f.severity {
                Severity::Ok => "  ok  ",
                Severity::Notice => "notice",
                Severity::Warning => " warn ",
                Severity::Error => "ERROR ",
            };
            println!("[{tag}] {:<12} {}", f.check, f.problem);
            if f.severity != Severity::Ok {
                println!("         {:<12} → {}", "", f.consequence);
                println!("         {:<12} fix: {}", "", f.remedy);
            }
        }
    })?;
    if worst == Severity::Error {
        std::process::exit(2);
    }
    Ok(())
}
