use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};

use crate::common::cancel::CancelToken;
use crate::common::process::{Cmd, Stream};
use crate::common::tools;
use crate::install::catalog::Catalog;
use crate::install::config::{self, GeneratedHost, HostInputs};
use crate::install::exec::ETC_NIXOS;
use crate::install::hardware::Recommendations;
use crate::install::log::{Log, WORK_DIR, private_dir};
use crate::install::model::Choices;
use crate::install::probe::{Probe, RunMode};
use crate::install::settings::ConfigSource;
use crate::install::storage::{self, Ids, MAPPER, MNT, Mode, Plan, SUDO};

pub const NIX_FEATURES: [&str; 2] = ["--extra-experimental-features", "nix-command flakes"];

pub struct PreflightInput {
    pub catalog: Arc<Catalog>,
    pub probe: Arc<Probe>,
    pub rec: Recommendations,
    pub choices: Choices,
    /// Missing privileges are reported instead of stopping the review.
    pub dry_run: bool,
}

#[derive(Clone, Debug)]
pub struct Deploy {
    /// Flake reference passed to `nixos-install --flake <flake>#<attr>`.
    pub flake: String,
    pub attr: String,
    /// Local directory copied to /mnt/etc/nixos before deployment.
    pub copy_from: Option<PathBuf>,
    /// The flake lives on the target and can only be checked after mounting.
    pub check_after_mount: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DryRun {
    pub build: Vec<String>,
    pub fetch: Vec<String>,
    pub fetch_size: Option<String>,
    /// Builds that are more than assembling the configuration.
    pub heavy: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Preflight {
    /// `None` on a first start, which configures the running system.
    pub plan: Option<Plan>,
    /// Whether the new configuration is built and activated now; on a first start without the
    /// network it may only be saved for `rot apply`.
    pub apply: bool,
    pub host: Option<GeneratedHost>,
    pub host_dir: PathBuf,
    pub deploy: Deploy,
    pub dry: Option<DryRun>,
    pub notes: Vec<String>,
    /// Statements the user must acknowledge before installing.
    pub acks: Vec<String>,
    pub commands: Vec<String>,
}

pub fn host_dir() -> PathBuf {
    Path::new(WORK_DIR).join("host")
}

pub fn mounts_under(prefix: &str) -> Vec<String> {
    let text = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut out: Vec<String> = text
        .lines()
        .filter_map(|l| l.split(' ').nth(4))
        .map(unescape_mount)
        .filter(|m| m == prefix || m.starts_with(&format!("{prefix}/")))
        .collect();
    out.sort();
    out.dedup();
    out
}

fn unescape_mount(s: &str) -> String {
    // mountinfo escapes space, tab, newline and backslash as \ooo.
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 4])
                .ok()
                .and_then(|o| u8::from_str_radix(o, 8).ok())
        {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn mapper_open() -> bool {
    Path::new("/dev/mapper").join(MAPPER).exists()
}

/// Check that privileged commands can run without a password prompt.
pub fn check_sudo(cancel: &CancelToken) -> Result<()> {
    if tools::is_root() {
        return Ok(());
    }
    let f = Cmd::tool("true")?.elevate(SUDO).capture(cancel)?;
    if !f.success() {
        bail!(
            "rot-install runs as {} and needs passwordless sudo for disk operations (sudo -n failed: {}). On Rot installer images this is configured for the live user; elsewhere run rot-install as a user with passwordless sudo.",
            std::env::var("USER").unwrap_or_else(|_| "this user".into()),
            f.stderr_str().trim()
        );
    }
    Ok(())
}

fn installable(flake: &str, attr: &str, tail: &str) -> String {
    format!("{flake}#nixosConfigurations.\"{attr}\".{tail}")
}

fn run_logged(
    cmd: Cmd,
    what: &str,
    log: &Log,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(String),
) -> Result<crate::common::process::Finished> {
    log.cmd(&cmd);
    let f = cmd.own_process_group().stream(cancel, |stream, line| {
        log.output(line);
        if stream == Stream::Stderr && !line.trim().is_empty() {
            progress(line.to_string());
        }
    })?;
    if f.cancelled {
        bail!("{what} was cancelled");
    }
    if !f.status.success() {
        bail!(f.describe_failure(what));
    }
    Ok(f)
}

pub fn run(
    input: PreflightInput,
    log: &Log,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(String),
) -> Result<Preflight> {
    let PreflightInput {
        catalog,
        probe,
        rec,
        choices,
        dry_run,
    } = input;
    let mut notes = Vec::new();
    let mut acks = Vec::new();

    if let Some(p) = probe.blocking_problem() {
        bail!("{p}");
    }

    let first_start = probe.run_mode == RunMode::FirstBoot;
    let plan = if first_start {
        if !tools::is_root() && !dry_run {
            bail!("Setting up Rot on its first start needs root privileges.");
        }
        None
    } else {
        progress("Planning storage".into());
        let ids = Ids::generate()?;
        Some(storage::plan(&choices.storage, &probe, &ids)?)
    };

    if let Some(plan) = &plan {
        progress("Checking privileges and mount points".into());
        if let Err(e) = check_sudo(cancel) {
            if !dry_run {
                return Err(e);
            }
            notes.push(format!("{e:#}"));
        }
        let busy = mounts_under(MNT);
        if !busy.is_empty() {
            bail!(
                "Something is already mounted under {MNT} ({}). Unmount it first, for example with `sudo umount -R {MNT}` in the shell (F2).",
                busy.join(", ")
            );
        }
        if mapper_open() {
            bail!(
                "/dev/mapper/{MAPPER} is already open. Close it first with `sudo cryptsetup close {MAPPER}` in the shell (F2)."
            );
        }
        if plan.resize.is_some() && !tools::is_root() && !dry_run {
            bail!("Shrinking a partition needs the installer to run as root.");
        }
    }
    let mut apply = true;

    let dir = host_dir();
    private_dir(Path::new(WORK_DIR))?;
    let (host, deploy) = match &choices.source {
        ConfigSource::Generated => {
            let scan = if first_start {
                let p = Path::new(ETC_NIXOS).join("hardware-configuration.nix");
                fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?
            } else {
                progress("Scanning hardware with nixos-generate-config".into());
                let scan_cmd = Cmd::tool("nixos-generate-config")?
                    .args(["--no-filesystems", "--show-hardware-config"]);
                log.cmd(&scan_cmd);
                scan_cmd
                    .run_checked(cancel, "nixos-generate-config")?
                    .stdout_str()
            };
            let mut host = config::generate(&HostInputs {
                catalog: &catalog,
                probe: &probe,
                rec: &rec,
                choices: &choices,
                plan: plan.as_ref(),
                hardware_scan: &scan,
            })?;
            let existing_lock = Path::new(ETC_NIXOS).join("flake.lock");
            if first_start && !host.lock_seeded && existing_lock.is_file() {
                let text = fs::read_to_string(&existing_lock)
                    .with_context(|| format!("reading {}", existing_lock.display()))?;
                host.files.push(("flake.lock".into(), text));
                host.lock_seeded = true;
                notes.push("flake.lock is the one this system came with.".into());
            }
            if dir.exists() {
                fs::remove_dir_all(&dir).with_context(|| format!("clearing {}", dir.display()))?;
            }
            fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
            for (name, contents) in &host.files {
                fs::write(dir.join(name), contents)
                    .with_context(|| format!("writing {}", dir.join(name).display()))?;
            }
            log.line(&format!(
                "generated host configuration in {}",
                dir.display()
            ));
            if host.lock_seeded {
                if !first_start {
                    notes.push("flake.lock was written from the release's pinned inputs; no lookup was needed.".into());
                }
            } else if first_start && choices.offline {
                apply = false;
                notes.push("Without a network the inputs of the host flake cannot be locked, so the settings are saved and this system keeps its current configuration until you run `rot apply` with a network.".into());
            } else {
                if choices.offline {
                    bail!(
                        "Offline installation needs the pinned inputs of the Rot release, but this installer image does not carry a complete lock seed. Connect to a network, or use an installer built from a published release."
                    );
                }
                progress("Locking flake inputs (network)".into());
                let lock = Cmd::tool("nix")?
                    .args(NIX_FEATURES)
                    .args(["flake", "lock"])
                    .arg(format!("path:{}", dir.display()));
                run_logged(lock, "nix flake lock", log, cancel, progress)?;
                let text = fs::read_to_string(dir.join("flake.lock"))
                    .context("nix flake lock did not write flake.lock")?;
                host.files.push(("flake.lock".into(), text));
                notes.push(
                    "flake.lock was resolved over the network from the release's flake URL.".into(),
                );
            }
            let deploy = Deploy {
                flake: if first_start {
                    ETC_NIXOS.to_string()
                } else {
                    format!("{MNT}/etc/nixos")
                },
                attr: host.host.clone(),
                copy_from: None,
                check_after_mount: false,
            };
            (Some(host), deploy)
        }
        ConfigSource::Existing { flake, attr } => {
            if let Some(e) = choices.source.error() {
                bail!("{e}");
            }
            let flake = flake.trimmed().to_string();
            let attr = attr.trimmed().to_string();
            let local = choices.source.local_path();
            let on_target = local.as_ref().is_some_and(|p| p.starts_with(MNT));
            if first_start {
                bail!("A first start always writes the host flake in {ETC_NIXOS}.");
            }
            let plan = plan.as_ref().context("no storage plan")?;
            if on_target && plan.mode != Mode::Recovery {
                bail!(
                    "{flake} is on the target, which is formatted by this plan. Use Recovery mode to install from a flake that is already on the disk, or give a flake outside {MNT}."
                );
            }
            if let Some(p) = &local
                && !on_target
                && !p.join("flake.nix").is_file()
            {
                bail!("{} has no flake.nix", p.display());
            }
            let deploy = if on_target {
                notes.push(format!(
                    "{flake} is checked after the target is mounted; any builds it needs run during installation."
                ));
                Deploy {
                    flake: flake.clone(),
                    attr,
                    copy_from: None,
                    check_after_mount: true,
                }
            } else if let Some(p) = local {
                let abs =
                    fs::canonicalize(&p).with_context(|| format!("resolving {}", p.display()))?;
                notes.push(format!(
                    "{} will be copied to {MNT}/etc/nixos and installed from there.",
                    abs.display()
                ));
                Deploy {
                    flake: format!("{MNT}/etc/nixos"),
                    attr,
                    copy_from: Some(abs),
                    check_after_mount: false,
                }
            } else {
                Deploy {
                    flake: flake.clone(),
                    attr,
                    copy_from: None,
                    check_after_mount: false,
                }
            };
            if !deploy.check_after_mount {
                let src = deploy
                    .copy_from
                    .as_ref()
                    .map(|p| format!("path:{}", p.display()))
                    .unwrap_or_else(|| flake.clone());
                progress(format!(
                    "Checking {src}#nixosConfigurations.\"{}\"",
                    deploy.attr
                ));
                let eval = Cmd::tool("nix")?
                    .args(NIX_FEATURES)
                    .args(["eval", "--raw"])
                    .arg(installable(
                        &src,
                        &deploy.attr,
                        "config.system.build.toplevel.drvPath",
                    ));
                run_logged(eval, "evaluating the host flake", log, cancel, progress)?;
                let fs_eval = Cmd::tool("nix")?
                    .args(NIX_FEATURES)
                    .args(["eval", "--json"])
                    .arg(installable(&src, &deploy.attr, "config.fileSystems"))
                    .args([
                        "--apply",
                        r#"fs: { root = fs."/".device or null; boot = fs."/boot".device or null; }"#,
                    ]);
                let out = run_logged(
                    fs_eval,
                    "reading the host flake's file systems",
                    log,
                    cancel,
                    progress,
                )?;
                let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
                let (root_ok, boot_ok) = plan.accepted_devices();
                let root = v
                    .get("root")
                    .and_then(|x| x.as_str())
                    .unwrap_or("(none)")
                    .to_string();
                let boot = v
                    .get("boot")
                    .and_then(|x| x.as_str())
                    .unwrap_or("(none)")
                    .to_string();
                if !root_ok.contains(&root) {
                    acks.push(format!(
                        "Your flake mounts / from {root}, but this plan's root is {}. The installed system may not boot unless your flake matches.",
                        root_ok.join(" or ")
                    ));
                }
                if !boot_ok.contains(&boot) {
                    acks.push(format!(
                        "Your flake mounts /boot from {boot}, but this plan's EFI system partition is {}.",
                        boot_ok.join(" or ")
                    ));
                }
            }
            (None, deploy)
        }
    };

    let dry = if deploy.check_after_mount || !apply {
        None
    } else {
        let src = match (&host, &deploy.copy_from) {
            (Some(_), _) => format!("path:{}", dir.display()),
            (None, Some(p)) => format!("path:{}", p.display()),
            (None, None) => deploy.flake.clone(),
        };
        progress("Checking what will be downloaded and built (nix build --dry-run)".into());
        let mut cmd = Cmd::tool("nix")?
            .args(NIX_FEATURES)
            .args(["build", "--dry-run", "--no-link"])
            .arg(installable(
                &src,
                &deploy.attr,
                "config.system.build.toplevel",
            ));
        if choices.offline {
            cmd = cmd.arg("--offline");
        }
        let out = run_logged(cmd, "the dry run", log, cancel, progress)?;
        let dry = parse_dry_run(&out.stderr_str());
        if first_start && choices.offline && !(dry.fetch.is_empty() && dry.heavy.is_empty()) {
            apply = false;
            notes.push(format!(
                "Your choices need {} downloads or builds, which are not possible without a network. They are saved, and this system keeps its current desktop and settings until you run `rot apply` with a network. Your user account is created now.",
                dry.fetch.len() + dry.heavy.len()
            ));
        } else if choices.offline {
            if !dry.fetch.is_empty() {
                bail!(
                    "Offline installation is not possible: {} store paths are not on this installer and would have to be downloaded. Connect to a network and choose online installation.",
                    dry.fetch.len()
                );
            }
            if !dry.heavy.is_empty() {
                bail!(
                    "Offline installation is not possible: {} packages would have to be built from source, which usually needs downloads. Connect to a network and choose online installation.",
                    dry.heavy.len()
                );
            }
        } else if !dry.heavy.is_empty() {
            acks.push(format!(
                "{} package{} not available from a binary cache and must be compiled on this computer, which can take a long time.",
                dry.heavy.len(),
                if dry.heavy.len() == 1 { " is" } else { "s are" }
            ));
        }
        Some(dry)
    };

    let commands = match &plan {
        Some(p) => storage::review_commands(p)?,
        None if apply => vec![format!(
            "nixos-rebuild switch --flake {}#{}",
            deploy.flake, deploy.attr
        )],
        None => Vec::new(),
    };
    Ok(Preflight {
        plan,
        apply,
        host,
        host_dir: dir,
        deploy,
        dry,
        notes,
        acks,
        commands,
    })
}

/// Derivations that only assemble the configuration (cheap local builds).
fn is_assembly(name: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "nixos-system-",
        "etc",
        "system-path",
        "initrd-",
        "unit-",
        "user-units",
        "system-units",
        "X-Restart-Triggers",
        "X-Reload-Triggers",
        "dbus-",
        "users-groups",
        "system-generators",
        "system-shutdown",
        "kernel-modules",
        "firmware",
        "udev-rules",
        "extra-udev-rules",
        "hwdb",
        "set-environment",
        "activate",
        "dry-activate",
        "pre-switch-checks",
        "local-cmds",
        "closure-info",
        "append-initrd-secrets",
        "install-systemd-boot",
        "systemd-boot",
        "nixos-generate-config",
        "nixos-version",
        "nixos-help",
        "nixos-manual",
        "options",
        "manual-",
        "man-paths",
        "man-cache",
        "fontconfig",
        "fonts",
        "mime",
        "desktops",
        "icon-theme",
        "xdg-",
        "sudoers",
        "pam-",
        "nsswitch",
        "hosts",
        "issue",
        "os-release",
        "lsb-release",
        "rot-host-source",
        "rot-release",
        "rot-theme",
        "rot-catalog",
        "check-",
        "builder.pl",
        "boot.json",
        "linux-",
        "nix.conf",
        "registry.json",
        "tmpfiles.d",
        "sysctl.d",
        "modules-load.d",
        "binfmt",
        "environment",
        "profile",
        "bashrc",
        "inputrc",
        "zshenv",
        "greetd",
        "sway-config",
        "session",
        "wrapper",
        "polkit",
        "portal",
        "units",
        "unit-script",
        "stage-",
        "initrd",
    ];
    const SUFFIXES: &[&str] = &[
        ".conf",
        ".json",
        ".service",
        ".socket",
        ".timer",
        ".target",
        ".path",
        ".mount",
        ".automount",
        ".slice",
        ".scope",
        ".sh",
        ".rules",
        ".ini",
        ".toml",
        ".yaml",
        ".xml",
        ".env",
        ".desktop",
        "-units",
        "-config",
        "-wrapped",
        "-wrappers",
        "-env",
        "-link",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p)) || SUFFIXES.iter().any(|s| name.ends_with(s))
}

fn store_name(path: &str) -> String {
    let base = path.trim().trim_start_matches("/nix/store/");
    let base = base.split_once('-').map(|(_, n)| n).unwrap_or(base);
    base.trim_end_matches(".drv").to_string()
}

/// Parse the "will be built" and "will be fetched" lists Nix prints for `--dry-run`.
pub fn parse_dry_run(stderr: &str) -> DryRun {
    #[derive(PartialEq)]
    enum Sec {
        None,
        Build,
        Fetch,
    }
    let mut sec = Sec::None;
    let mut dry = DryRun::default();
    for line in stderr.lines() {
        let t = line.trim();
        if t.contains("will be built") {
            sec = Sec::Build;
            continue;
        }
        if t.contains("will be fetched") {
            sec = Sec::Fetch;
            if let (Some(a), Some(b)) = (t.find('('), t.rfind(')'))
                && a < b
            {
                dry.fetch_size = Some(t[a + 1..b].to_string());
            }
            continue;
        }
        if t.starts_with("/nix/store/") {
            match sec {
                Sec::Build => dry.build.push(t.to_string()),
                Sec::Fetch => dry.fetch.push(t.to_string()),
                Sec::None => {}
            }
        } else if !line.starts_with(' ') {
            sec = Sec::None;
        }
    }
    dry.heavy = dry
        .build
        .iter()
        .map(|p| store_name(p))
        .filter(|n| !is_assembly(n))
        .collect();
    dry
}

pub fn store_display_name(path: &str) -> String {
    store_name(path)
}
