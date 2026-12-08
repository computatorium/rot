use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};

use crate::common::cancel::CancelToken;
use crate::common::process::{Cmd, Finished};
use crate::common::secret::Secret;
use crate::install::event::AppEvent;
use crate::install::log::Log;
use crate::install::network::{self, NetStatus};
use crate::install::preflight::{
    self, NIX_FEATURES, Preflight, PreflightInput, mapper_open, mounts_under,
};
use crate::install::probe::{Probe, RunMode};
use crate::install::state::InstallState;
use crate::install::storage::{self, MNT, MNT_BOOT, MNT_EFI, Mode, Plan, SUDO};

pub enum Job {
    Probe(RunMode),
    Network,
    Preflight(Box<PreflightInput>),
    Install(Box<InstallJob>),
    Release,
    Reboot,
}

pub struct InstallJob {
    pub pre: Preflight,
    pub user: String,
    pub full_name: String,
    /// Login password; empty to leave passwords to the configuration.
    pub password: Secret,
    pub passphrase: Secret,
    pub offline: bool,
    /// Only open, mount, deploy, set the password and finish.
    pub retry: bool,
    /// First start: keep the running system, only add the user and save the configuration.
    pub later: bool,
}

/// Where the running system's settings live on a first start.
pub const ETC_NIXOS: &str = "/etc/nixos";
const SW: &str = "/run/current-system/sw/bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Recheck,
    Shrink,
    Partition,
    Encrypt,
    Format,
    Mount,
    Boot,
    Config,
    Check,
    Deploy,
    Entries,
    Account,
    Password,
    Finish,
}

impl Step {
    pub fn id(self) -> &'static str {
        match self {
            Step::Recheck => "recheck",
            Step::Shrink => "shrink",
            Step::Partition => "partition",
            Step::Encrypt => "encrypt",
            Step::Format => "format",
            Step::Mount => "mount",
            Step::Boot => "boot",
            Step::Config => "config",
            Step::Check => "check",
            Step::Deploy => "deploy",
            Step::Entries => "entries",
            Step::Account => "account",
            Step::Password => "password",
            Step::Finish => "finish",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Step::Recheck => "Check the disks again",
            Step::Shrink => "Shrink a file system",
            Step::Partition => "Create partitions",
            Step::Encrypt => "Set up encryption",
            Step::Format => "Create file systems",
            Step::Mount => "Mount the target",
            Step::Boot => "Keep the known-good boot payload",
            Step::Config => "Write the configuration",
            Step::Check => "Check the host flake",
            Step::Deploy => "Install the system",
            Step::Entries => "Add the other systems to the boot menu",
            Step::Account => "Create the user account",
            Step::Password => "Set the login password",
            Step::Finish => "Unmount and finish",
        }
    }

    /// Steps after which the target can be redeployed without formatting.
    pub fn deploy_phase(self) -> bool {
        matches!(
            self,
            Step::Check | Step::Deploy | Step::Entries | Step::Password | Step::Finish
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub step: Step,
    pub message: String,
    pub cancelled: bool,
    pub formatted: bool,
}

pub enum WorkerMsg {
    Probed { probe: Box<Probe>, net: NetStatus },
    Net(NetStatus),
    Progress(String),
    Preflight(Result<Box<Preflight>, String>),
    Steps(Vec<Step>),
    Step(Step, StepStatus),
    Line(String),
    Installed(Result<(), Failure>),
    Released(Result<(), String>),
    Reboot(Result<(), String>),
}

pub struct Worker {
    jobs: Sender<Job>,
    pub cancel: CancelToken,
}

impl Worker {
    pub fn spawn(events: Sender<AppEvent>, log: Log) -> Result<Worker> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        thread::Builder::new()
            .name("rot-worker".into())
            .spawn(move || worker_loop(rx, events, log, token))
            .context("starting the worker thread")?;
        Ok(Worker { jobs, cancel })
    }

    pub fn submit(&self, job: Job) {
        let _ = self.jobs.send(job);
    }
}

fn worker_loop(rx: Receiver<Job>, events: Sender<AppEvent>, log: Log, cancel: CancelToken) {
    let emit = |m: WorkerMsg| {
        let _ = events.send(AppEvent::Worker(m));
    };
    for job in rx {
        cancel.reset();
        match job {
            Job::Probe(run_mode) => {
                let probe = Probe::run(&cancel, run_mode);
                for p in &probe.problems {
                    log.line(&format!("probe: {p}"));
                }
                let net = network::status(&cancel);
                emit(WorkerMsg::Probed {
                    probe: Box::new(probe),
                    net,
                });
            }
            Job::Network => emit(WorkerMsg::Net(network::status(&cancel))),
            Job::Preflight(input) => {
                log.line("preparing the review");
                let mut progress = |s: String| emit(WorkerMsg::Progress(s));
                let r = preflight::run(*input, &log, &cancel, &mut progress);
                if let Err(e) = &r {
                    log.line(&format!("review failed: {e:#}"));
                }
                emit(WorkerMsg::Preflight(
                    r.map(Box::new).map_err(|e| format!("{e:#}")),
                ));
            }
            Job::Install(job) => {
                let r = install(&job, &log, &cancel, &emit);
                match &r {
                    Ok(()) => log.line("installation finished"),
                    Err(f) => log.line(&format!(
                        "installation stopped at {}: {}",
                        f.step.id(),
                        f.message
                    )),
                }
                emit(WorkerMsg::Installed(r));
            }
            Job::Release => {
                let r = release(&log, &cancel).map_err(|e| format!("{e:#}"));
                emit(WorkerMsg::Released(r));
            }
            Job::Reboot => {
                log.line("rebooting");
                let r = Cmd::tool("systemctl")
                    .and_then(|c| {
                        c.arg("reboot")
                            .elevate(SUDO)
                            .run_checked(&cancel, "systemctl reboot")
                    })
                    .map(|_| ())
                    .map_err(|e| format!("{e:#}"));
                emit(WorkerMsg::Reboot(r));
            }
        }
    }
}

struct Ctx<'a> {
    log: &'a Log,
    cancel: &'a CancelToken,
    emit: &'a dyn Fn(WorkerMsg),
}

impl Ctx<'_> {
    fn say(&self, s: impl Into<String>) {
        let s = s.into();
        self.log.line(&s);
        (self.emit)(WorkerMsg::Line(s));
    }

    /// Success is judged by the exit status alone, even if cancellation was requested meanwhile.
    fn run(&self, cmd: Cmd, what: &str) -> Result<Finished> {
        self.log.cmd(&cmd);
        (self.emit)(WorkerMsg::Line(format!("$ {}", cmd.display())));
        let f = cmd.stream(self.cancel, |_, line| {
            self.log.output(line);
            (self.emit)(WorkerMsg::Line(line.to_string()));
        })?;
        if !f.status.success() {
            let mut msg = f.describe_failure(what);
            if f.cancelled {
                msg.push_str(" (cancelled)");
            }
            bail!(msg);
        }
        Ok(f)
    }

    fn test(&self, cmd: Cmd) -> Result<bool> {
        self.log.cmd(&cmd);
        Ok(cmd.capture(self.cancel)?.status.success())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path_env() -> String {
    std::env::var("PATH").unwrap_or_else(|_| "/run/wrappers/bin:/run/current-system/sw/bin".into())
}

pub fn steps_for(job: &InstallJob) -> Vec<Step> {
    let Some(plan) = &job.pre.plan else {
        let mut v = vec![Step::Config];
        if job.later || !job.pre.apply {
            v.push(Step::Account);
        } else {
            v.push(Step::Deploy);
        }
        if !job.password.is_empty() {
            v.push(Step::Password);
        }
        if job.later {
            v.retain(|s| *s != Step::Config);
        }
        return v;
    };
    let mut v = Vec::new();
    if job.retry {
        if plan.root.luks.is_some() {
            v.push(Step::Encrypt);
        }
        v.push(Step::Mount);
    } else {
        v.push(Step::Recheck);
        if plan.resize.is_some() {
            v.push(Step::Shrink);
        }
        if !plan.new_parts.is_empty() {
            v.push(Step::Partition);
        }
        if plan.root.luks.is_some() {
            v.push(Step::Encrypt);
        }
        if plan.root.format || plan.esp.format_volid.is_some() || plan.xboot.is_some() {
            v.push(Step::Format);
        }
        v.push(Step::Mount);
        if plan.apple {
            v.push(Step::Boot);
        }
        if job.pre.host.is_some() || job.pre.deploy.copy_from.is_some() {
            v.push(Step::Config);
        }
    }
    if job.pre.deploy.check_after_mount {
        v.push(Step::Check);
    }
    v.push(Step::Deploy);
    if !plan.chainload.is_empty() {
        v.push(Step::Entries);
    }
    if !job.user.is_empty() && !job.password.is_empty() {
        v.push(Step::Password);
    }
    v.push(Step::Finish);
    v
}

fn install(
    job: &InstallJob,
    log: &Log,
    cancel: &CancelToken,
    emit: &dyn Fn(WorkerMsg),
) -> Result<(), Failure> {
    let ctx = Ctx { log, cancel, emit };
    let steps = steps_for(job);
    emit(WorkerMsg::Steps(steps.clone()));
    let tracked = job.pre.plan.is_some();
    let mut state = match (&job.pre.plan, job.retry, InstallState::load()) {
        (Some(_), true, Some(s)) => s,
        (Some(plan), _, _) => InstallState {
            version: 1,
            started: now(),
            host: job.pre.deploy.attr.clone(),
            root_device: plan.root.device.clone(),
            esp_device: plan.esp.device.clone(),
            encrypted: plan.root.luks.is_some(),
            ..InstallState::default()
        },
        (None, _, _) => InstallState::default(),
    };
    if tracked && let Err(e) = state.save() {
        ctx.say(format!(
            "warning: could not save the installer state: {e:#}"
        ));
    }
    log.line(&format!(
        "installing {} ({}, retry: {}, later: {})",
        job.pre.deploy.attr,
        job.pre
            .plan
            .as_ref()
            .map_or("first start", |p| p.mode.name()),
        job.retry,
        job.later
    ));
    for &step in &steps {
        if cancel.is_cancelled() {
            return Err(Failure {
                step,
                message: "Cancelled before this step started.".into(),
                cancelled: true,
                formatted: state.formatted,
            });
        }
        emit(WorkerMsg::Step(step, StepStatus::Running));
        ctx.say(format!("== {}", step.label()));
        match run_step(step, job, &ctx, &mut state) {
            Ok(done) => {
                emit(WorkerMsg::Step(
                    step,
                    if done {
                        StepStatus::Done
                    } else {
                        StepStatus::Skipped
                    },
                ));
                if tracked && let Err(e) = state.mark(step.id()) {
                    ctx.say(format!(
                        "warning: could not save the installer state: {e:#}"
                    ));
                }
            }
            Err(e) => {
                let message = format!("{e:#}");
                ctx.say(format!("error: {message}"));
                emit(WorkerMsg::Step(step, StepStatus::Failed));
                return Err(Failure {
                    step,
                    message,
                    cancelled: cancel.is_cancelled(),
                    formatted: state.formatted,
                });
            }
        }
    }
    if tracked {
        state.finished = true;
        let _ = state.save();
    }
    Ok(())
}

fn run_step(step: Step, job: &InstallJob, ctx: &Ctx<'_>, state: &mut InstallState) -> Result<bool> {
    let Some(plan) = &job.pre.plan else {
        return running_step(step, job, ctx);
    };
    match step {
        Step::Recheck => {
            storage::recheck(plan, ctx.cancel)?;
            ctx.say("The disks match the reviewed plan.");
            Ok(true)
        }
        Step::Shrink => {
            let r = plan
                .resize
                .as_ref()
                .context("nothing to shrink in this plan")?;
            state.formatted = true;
            state.save()?;
            for (cmd, confirm) in storage::shrink_cmds(r)? {
                let cmd = if confirm {
                    cmd.stdin_bytes(b"y\n".to_vec())
                } else {
                    cmd
                };
                ctx.run(cmd, &format!("shrinking {}", r.part))?;
            }
            Ok(true)
        }
        Step::Partition => {
            state.formatted = true;
            state.save()?;
            for cmd in storage::partition_cmds(plan)? {
                ctx.run(cmd, "partitioning")?;
            }
            let disk = plan.part_disk.clone().context("no disk to partition")?;
            wait_for_partitions(plan, &disk, ctx)?;
            Ok(true)
        }
        Step::Encrypt => {
            let luks = plan
                .root
                .luks
                .as_ref()
                .context("no encryption in this plan")?;
            if job.passphrase.is_empty() {
                bail!("no encryption passphrase was given");
            }
            if luks.format && !job.retry {
                state.formatted = true;
                state.save()?;
                ctx.run(
                    storage::wipe_cmd(&plan.root.device)?,
                    "clearing old signatures",
                )?;
                ctx.say("Encrypting (passphrase on standard input)");
                ctx.run(
                    storage::luks_format_cmd(&plan.root.device, &luks.uuid)?
                        .stdin_secret(job.passphrase.clone()),
                    "cryptsetup luksFormat",
                )?;
            }
            if mapper_open() {
                ctx.say(format!("/dev/mapper/{} is already open.", storage::MAPPER));
                return Ok(false);
            }
            ctx.run(
                storage::luks_open_cmd(&plan.root.device)?.stdin_secret(job.passphrase.clone()),
                "unlocking the encrypted partition",
            )
            .map_err(|e| {
                if plan.mode == Mode::Recovery {
                    anyhow!("{e:#}\nCheck the passphrase on the storage screen.")
                } else {
                    e
                }
            })?;
            settle(ctx)?;
            Ok(true)
        }
        Step::Format => {
            let mut did = false;
            if let Some(volid) = &plan.esp.format_volid {
                state.formatted = true;
                state.save()?;
                ctx.run(
                    storage::wipe_cmd(&plan.esp.device)?,
                    "clearing old signatures",
                )?;
                ctx.run(
                    storage::mkfs_vfat_cmd(&plan.esp.device, storage::ESP_LABEL, volid)?,
                    "mkfs.vfat",
                )?;
                did = true;
            }
            if let Some(x) = &plan.xboot {
                state.formatted = true;
                state.save()?;
                ctx.run(storage::wipe_cmd(&x.device)?, "clearing old signatures")?;
                ctx.run(
                    storage::mkfs_vfat_cmd(&x.device, storage::XBOOT_LABEL, &x.volid)?,
                    "mkfs.vfat",
                )?;
                did = true;
            }
            if plan.root.format {
                state.formatted = true;
                state.save()?;
                if plan.root.luks.is_none() {
                    ctx.run(
                        storage::wipe_cmd(&plan.root.device)?,
                        "clearing old signatures",
                    )?;
                }
                let uuid = plan
                    .root
                    .fs_uuid
                    .as_deref()
                    .context("no file system UUID was chosen")?;
                ctx.run(
                    storage::mkfs_root_cmd(&plan.root_fs_device(), uuid)?,
                    "mkfs.ext4",
                )?;
                did = true;
            }
            settle(ctx)?;
            Ok(did)
        }
        Step::Mount => {
            let mounted = mounts_under(MNT);
            let mut did = false;
            for (target, cmds) in storage::mount_cmds(plan)? {
                if mounted.iter().any(|m| m == target) {
                    continue;
                }
                if target == MNT {
                    ctx.run(
                        Cmd::tool("install")?
                            .args(["-d", "-m", "0755", MNT])
                            .elevate(SUDO),
                        "creating the mount point",
                    )?;
                }
                for cmd in cmds {
                    ctx.run(cmd, "mounting the target")?;
                }
                did = true;
            }
            if !did {
                ctx.say("The target is already mounted.");
            }
            Ok(did)
        }
        Step::Boot => {
            let current = format!("{MNT_BOOT}/m1n1/boot.bin");
            let known = format!("{MNT_BOOT}/m1n1/boot.bin.known-good");
            if !ctx.test(
                Cmd::tool("test")?
                    .args(["-f", current.as_str()])
                    .elevate(SUDO),
            )? {
                ctx.say("There is no m1n1/boot.bin on the EFI system partition; nothing to keep.");
                return Ok(false);
            }
            if ctx.test(
                Cmd::tool("test")?
                    .args(["-e", known.as_str()])
                    .elevate(SUDO),
            )? {
                ctx.say("A known-good m1n1 copy already exists and is left unchanged.");
                return Ok(false);
            }
            ctx.run(
                Cmd::tool("cp")?
                    .args(["-p", current.as_str(), known.as_str()])
                    .elevate(SUDO),
                "copying the m1n1 boot payload",
            )?;
            Ok(true)
        }
        Step::Config => write_config(job, ctx),
        Step::Check => {
            let flake = job.pre.deploy.flake.as_str();
            let attr = job.pre.deploy.attr.as_str();
            let local = if flake.starts_with('/') {
                format!("path:{flake}")
            } else {
                flake.to_string()
            };
            let eval = Cmd::tool("nix")?
                .args(NIX_FEATURES)
                .args(["eval", "--raw"])
                .arg(format!(
                    "{local}#nixosConfigurations.\"{attr}\".config.system.build.toplevel.drvPath"
                ));
            ctx.run(eval, "evaluating the host flake")?;
            let fs_eval = Cmd::tool("nix")?
                .args(NIX_FEATURES)
                .args(["eval", "--json"])
                .arg(format!(
                    "{local}#nixosConfigurations.\"{attr}\".config.fileSystems"
                ))
                .args([
                    "--apply",
                    r#"fs: { root = fs."/".device or null; boot = fs."/boot".device or null; }"#,
                ]);
            let out = ctx.run(fs_eval, "reading the host flake's file systems")?;
            let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
            let (root_ok, boot_ok) = plan.accepted_devices();
            let root = v.get("root").and_then(|x| x.as_str()).unwrap_or("(none)");
            let boot = v.get("boot").and_then(|x| x.as_str()).unwrap_or("(none)");
            if !root_ok.iter().any(|d| d == root) {
                ctx.say(format!(
                    "warning: the flake mounts / from {root}; the mounted root is {}.",
                    root_ok.join(" or ")
                ));
            }
            if !boot_ok.iter().any(|d| d == boot) {
                ctx.say(format!(
                    "warning: the flake mounts /boot from {boot}; the mounted EFI system partition is {}.",
                    boot_ok.join(" or ")
                ));
            }
            Ok(true)
        }
        Step::Deploy => {
            let target = format!("{}#{}", job.pre.deploy.flake, job.pre.deploy.attr);
            let mut cmd = Cmd::tool("nixos-install")?
                .env("PATH", path_env())
                .args(["--root", MNT, "--flake"])
                .arg(&target)
                .args(["--no-root-password", "--no-channel-copy"]);
            if job.offline {
                // Only the installer's own store, which nixos-install adds as a substituter, may provide paths.
                cmd = cmd.args(["--option", "substituters", ""]);
            }
            ctx.run(cmd.elevate(SUDO).own_process_group(), "nixos-install")?;
            Ok(true)
        }
        Step::Entries => {
            let dir = format!("{MNT_EFI}/loader/entries");
            ctx.run(
                Cmd::tool("install")?
                    .args(["-d", "-m", "0700", dir.as_str()])
                    .elevate(SUDO),
                "creating the boot entry directory",
            )?;
            for l in &plan.chainload {
                let path = format!("{dir}/{}", storage::chainload_entry_name(l));
                ctx.say(format!("Writing {path}"));
                ctx.run(
                    Cmd::tool("install")?
                        .args(["-m", "0600", "/dev/stdin", path.as_str()])
                        .stdin_bytes(storage::chainload_entry(l).into_bytes())
                        .elevate(SUDO),
                    "writing a boot menu entry",
                )?;
            }
            Ok(true)
        }
        Step::Account => bail!("this step only runs on a first start"),
        Step::Password => {
            let passwd = std::fs::read_to_string(format!("{MNT}/etc/passwd"))
                .context("reading the installed system's /etc/passwd")?;
            let prefix = format!("{}:", job.user);
            if !passwd.lines().any(|l| l.starts_with(&prefix)) {
                bail!(
                    "the installed configuration defines no user named {}; set passwords from the shell with `sudo nixos-enter --root {MNT} -- passwd <user>`",
                    job.user
                );
            }
            ctx.say(format!(
                "Setting the password of {} (on standard input)",
                job.user
            ));
            let line = Secret::new(format!("{}:{}\n", job.user, job.password.expose()));
            ctx.run(
                Cmd::tool("nixos-enter")?
                    .env("PATH", path_env())
                    .args([
                        "--root",
                        MNT,
                        "--",
                        "/nix/var/nix/profiles/system/sw/bin/chpasswd",
                    ])
                    .stdin_secret(line)
                    .elevate(SUDO),
                "setting the password",
            )?;
            Ok(true)
        }
        Step::Finish => {
            ctx.run(Cmd::tool("sync")?, "sync")?;
            release_with(ctx)?;
            Ok(true)
        }
    }
}

/// Steps of a first start, which configure the running system.
fn running_step(step: Step, job: &InstallJob, ctx: &Ctx<'_>) -> Result<bool> {
    match step {
        Step::Config => write_config(job, ctx),
        Step::Deploy => {
            let target = format!("{}#{}", job.pre.deploy.flake, job.pre.deploy.attr);
            let mut cmd = Cmd::tool("nixos-rebuild")?
                .env("PATH", path_env())
                .args(["switch", "--flake"])
                .arg(&target);
            if job.offline {
                cmd = cmd.args(["--option", "substituters", ""]);
            }
            ctx.run(cmd.own_process_group(), "nixos-rebuild switch")?;
            Ok(true)
        }
        Step::Account => {
            if user_exists("", &job.user)? {
                ctx.say(format!("The user {} already exists.", job.user));
                return Ok(false);
            }
            let groups = std::fs::read_to_string("/etc/group").unwrap_or_default();
            let wanted: Vec<&str> = ["wheel", "networkmanager"]
                .into_iter()
                .filter(|g| groups.lines().any(|l| l.starts_with(&format!("{g}:"))))
                .collect();
            let mut cmd = Cmd::tool(&format!("{SW}/useradd"))?.arg("-m");
            if !job.full_name.is_empty() {
                cmd = cmd.args(["-c", job.full_name.as_str()]);
            }
            if !wanted.is_empty() {
                cmd = cmd.args(["-G", wanted.join(",").as_str()]);
            }
            ctx.run(cmd.arg(&job.user), "useradd")?;
            Ok(true)
        }
        Step::Password => {
            if !user_exists("", &job.user)? {
                bail!("the system has no user named {}", job.user);
            }
            ctx.say(format!(
                "Setting the password of {} (on standard input)",
                job.user
            ));
            let line = Secret::new(format!("{}:{}\n", job.user, job.password.expose()));
            ctx.run(
                Cmd::tool(&format!("{SW}/chpasswd"))?.stdin_secret(line),
                "setting the password",
            )?;
            Ok(true)
        }
        other => bail!("{} does not apply to a first start", other.label()),
    }
}

fn user_exists(root: &str, user: &str) -> Result<bool> {
    let passwd = std::fs::read_to_string(format!("{root}/etc/passwd"))
        .with_context(|| format!("reading {root}/etc/passwd"))?;
    let prefix = format!("{user}:");
    Ok(passwd.lines().any(|l| l.starts_with(&prefix)))
}

fn settle(ctx: &Ctx<'_>) -> Result<()> {
    ctx.run(
        Cmd::tool("udevadm")?
            .args(["settle", "--timeout=30"])
            .elevate(SUDO),
        "udevadm settle",
    )?;
    Ok(())
}

/// The kernel and udev must know new partitions before anything refers to their PARTUUID.
fn wait_for_partitions(plan: &Plan, disk: &str, ctx: &Ctx<'_>) -> Result<()> {
    let missing = || -> Vec<String> {
        plan.new_parts
            .iter()
            .map(|p| format!("/dev/disk/by-partuuid/{}", p.partuuid))
            .filter(|l| !Path::new(l).exists())
            .collect()
    };
    settle(ctx)?;
    if missing().is_empty() {
        return Ok(());
    }
    // The kernel keeps the old table of a disk that has mounted partitions (installing next
    // to the running system); partx updates the changed partitions one by one.
    ctx.say("Asking the kernel to re-read the partition table");
    ctx.run(
        Cmd::tool("partx")?.args(["-u", disk]).elevate(SUDO),
        "partx -u",
    )?;
    settle(ctx)?;
    let m = missing();
    if !m.is_empty() {
        bail!(
            "the new partitions did not appear ({}). The partition table was written; reboot the installer and use Recovery or Prepared partitions mode.",
            m.join(", ")
        );
    }
    Ok(())
}

fn write_config(job: &InstallJob, ctx: &Ctx<'_>) -> Result<bool> {
    let root = if job.pre.plan.is_some() { MNT } else { "" };
    let etc = format!("{root}/etc");
    let nixos = format!("{root}/etc/nixos");
    if job
        .pre
        .plan
        .as_ref()
        .is_some_and(|p| p.mode == Mode::Recovery)
        && ctx.test(
            Cmd::tool("test")?
                .args(["-e", nixos.as_str()])
                .elevate(SUDO),
        )?
    {
        let backup = format!("{MNT}/etc/nixos.before-rot-{}", now());
        ctx.say(format!("Keeping the previous configuration as {backup}"));
        ctx.run(
            Cmd::tool("mv")?
                .args(["-T", nixos.as_str(), backup.as_str()])
                .elevate(SUDO),
            "moving the previous configuration aside",
        )?;
    }
    ctx.run(
        Cmd::tool("install")?
            .args(["-d", "-m", "0755", etc.as_str(), nixos.as_str()])
            .elevate(SUDO),
        "creating /etc/nixos",
    )?;
    if let Some(host) = &job.pre.host {
        for (name, _) in &host.files {
            let src = job.pre.host_dir.join(name);
            let dst = format!("{nixos}/{name}");
            ctx.run(
                Cmd::tool("install")?
                    .args(["-m", "0644"])
                    .arg(&src)
                    .arg(&dst)
                    .elevate(SUDO),
                "installing the configuration",
            )?;
        }
        return Ok(true);
    }
    if let Some(src) = &job.pre.deploy.copy_from {
        let from = format!("{}/.", src.display());
        ctx.run(
            Cmd::tool("cp")?
                .args(["-a", "--no-preserve=ownership"])
                .arg(&from)
                .arg(&nixos)
                .elevate(SUDO),
            "copying the host flake",
        )?;
        ctx.run(
            Cmd::tool("chown")?
                .args(["-R", "root:root", nixos.as_str()])
                .elevate(SUDO),
            "setting ownership of /etc/nixos",
        )?;
        return Ok(true);
    }
    Ok(false)
}

fn release_with(ctx: &Ctx<'_>) -> Result<()> {
    if !mounts_under(MNT).is_empty() {
        ctx.run(
            Cmd::tool("umount")?.args(["-R", MNT]).elevate(SUDO),
            "unmounting the target",
        )?;
    }
    if mapper_open() {
        ctx.run(storage::luks_close_cmd()?, "closing the encrypted volume")?;
    }
    Ok(())
}

fn release(log: &Log, cancel: &CancelToken) -> Result<()> {
    let emit = |_: WorkerMsg| {};
    let ctx = Ctx {
        log,
        cancel,
        emit: &emit,
    };
    release_with(&ctx)
}
