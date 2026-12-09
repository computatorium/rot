//! Revalidation and execution of a reviewed plan, and the generic step
//! runner later installation phases use.
//!
//! [`execute`] refuses unless it runs as root, the confirmed digest equals the
//! plan's digest, and a fresh snapshot still yields exactly the same plan
//! (with every PARTUUID the plan uses still unique). It then hands the steps
//! to [`run_steps`], which resolves every program and secret before running
//! anything, verifies each step's devices immediately before it runs, writes
//! one JSON object per line to the log, and stops at the first failure.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Stream};
use rot_sys::secret::Secret;
use serde_json::json;

use crate::discover::Snapshot;
use crate::plan::{DiskIdentity, Plan, plan};
use crate::refusal::Refusal;
use crate::steps::{Step, StepInput, steps};
use crate::verify::{DeviceCheck, DeviceProbe, verify_device};

/// Compare a reviewed plan with a fresh snapshot: disk identities, partition
/// tables, mount state, uniqueness of every PARTUUID the plan uses, and the
/// digest of the plan recomputed from the stored request.
pub fn revalidate(reviewed: &Plan, fresh: &Snapshot) -> Result<(), Refusal> {
    for id in &reviewed.disks {
        let Some(disk) = fresh.storage.disk(&id.path) else {
            return Err(Refusal::Changed {
                what: id.path.clone(),
                detail: "the disk is no longer present".into(),
            });
        };
        let now = DiskIdentity::of(disk, fresh);
        let diffs = identity_diffs(id, &now);
        if !diffs.is_empty() {
            return Err(Refusal::Changed {
                what: id.path.clone(),
                detail: diffs.join("; "),
            });
        }
    }
    // A clone attached since review is not on the disks above: look everywhere.
    for u in reviewed.referenced_partuuids() {
        let devices = fresh.storage.partuuid_devices(&u);
        if devices.len() != 1 {
            return Err(Refusal::Changed {
                what: format!("PARTUUID {u}"),
                detail: if devices.is_empty() {
                    "no device carries it now".into()
                } else {
                    format!("it is now carried by {}", devices.join(", "))
                },
            });
        }
    }
    let again = plan(&reviewed.request, fresh)?;
    let (a, b) = (reviewed.digest(), again.digest());
    if a != b {
        return Err(Refusal::Changed {
            what: "The storage plan".into(),
            detail: "recomputing it from the current disks gives a different plan".into(),
        });
    }
    Ok(())
}

fn identity_diffs(was: &DiskIdentity, now: &DiskIdentity) -> Vec<String> {
    let mut d = Vec::new();
    let mut cmp = |what: &str, a: String, b: String| {
        if a != b {
            d.push(format!("{what} {a} -> {b}"));
        }
    };
    let o = |v: &Option<String>| v.clone().unwrap_or_else(|| "none".into());
    cmp("WWN", o(&was.wwn), o(&now.wwn));
    cmp("serial", o(&was.serial), o(&now.serial));
    cmp("model", o(&was.model), o(&now.model));
    cmp("size", was.size.to_string(), now.size.to_string());
    cmp(
        "logical sector size",
        was.log_sec.to_string(),
        now.log_sec.to_string(),
    );
    cmp(
        "physical sector size",
        was.phy_sec.to_string(),
        now.phy_sec.to_string(),
    );
    cmp("partition table type", o(&was.pttype), o(&now.pttype));
    cmp("partition table UUID", o(&was.ptuuid), o(&now.ptuuid));
    cmp(
        "read-only",
        was.read_only.to_string(),
        now.read_only.to_string(),
    );
    if was.partitions.len() != now.partitions.len() {
        d.push(format!(
            "{} partitions -> {}",
            was.partitions.len(),
            now.partitions.len()
        ));
    } else {
        for (a, b) in was.partitions.iter().zip(&now.partitions) {
            if a.in_use != b.in_use || a.held != b.held {
                d.push(format!("{} is now {}", b.path, in_use_text(b)));
            } else if a != b {
                d.push(format!("partition {} differs", a.path));
            }
        }
    }
    d
}

fn in_use_text(p: &crate::plan::PartIdentity) -> String {
    if p.in_use.is_empty() && !p.held {
        "not in use".into()
    } else if p.in_use.is_empty() {
        "held by the running system".into()
    } else {
        p.in_use.join(", ")
    }
}

/// Outcome of one command.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub success: bool,
    /// Failure description (exit status, last stderr lines).
    pub detail: String,
}

/// Runs commands. [`SystemRunner`] spawns them; tests substitute a recorder.
pub trait Runner {
    fn run(
        &self,
        step: &Step,
        cmd: Cmd,
        cancel: &CancelToken,
        on_line: &mut dyn FnMut(Stream, &str),
    ) -> anyhow::Result<Outcome>;
}

/// Spawns commands with [`Cmd::stream`].
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(
        &self,
        step: &Step,
        cmd: Cmd,
        cancel: &CancelToken,
        on_line: &mut dyn FnMut(Stream, &str),
    ) -> anyhow::Result<Outcome> {
        let f = cmd.stream(cancel, |s, l| on_line(s, l))?;
        Ok(Outcome {
            success: f.success(),
            detail: f.describe_failure(&step.label),
        })
    }
}

/// Reads a device for [`verify_device`].
pub type Probe<'a> = &'a dyn Fn(&DeviceCheck, &CancelToken) -> anyhow::Result<DeviceProbe>;

/// Everything execution needs from its environment. Commands run as the
/// current user, which must be root (no sudo or other elevation is used).
pub struct Executor<'a> {
    /// Log commands only; run nothing (revalidation still happens).
    pub dry_run: bool,
    /// Secrets steps read on stdin, by name ([`crate::steps::LUKS_SECRET`]
    /// for the encryption passphrase). Never logged or put in argv.
    pub secrets: BTreeMap<String, Secret>,
    pub cancel: CancelToken,
    /// Produces a fresh snapshot for revalidation; required by [`execute`].
    pub rediscover: Option<&'a dyn Fn() -> anyhow::Result<Snapshot>>,
    pub runner: &'a dyn Runner,
    /// Program name -> absolute path (default: [`rot_sys::tools::find`]).
    pub resolve: &'a dyn Fn(&str) -> Option<PathBuf>,
    /// Device probe for per-step verification (default: [`crate::verify::probe_device`]).
    pub probe: Probe<'a>,
    /// Whether the process runs as root (default: [`rot_sys::tools::is_root`]).
    pub is_root: &'a dyn Fn() -> bool,
    /// JSON-lines log.
    pub log: RefCell<&'a mut dyn Write>,
}

impl<'a> Executor<'a> {
    pub fn new(runner: &'a dyn Runner, log: &'a mut dyn Write) -> Self {
        Executor {
            dry_run: false,
            secrets: BTreeMap::new(),
            cancel: CancelToken::new(),
            rediscover: None,
            runner,
            resolve: &rot_sys::tools::find,
            probe: &crate::verify::probe_device,
            is_root: &rot_sys::tools::is_root,
            log: RefCell::new(log),
        }
    }

    /// Set the secret `name` (e.g. [`crate::steps::LUKS_SECRET`]).
    pub fn secret(&mut self, name: &str, value: Secret) {
        self.secrets.insert(name.to_string(), value);
    }

    fn emit(&self, v: serde_json::Value) -> Result<(), ExecError> {
        let mut w = self.log.borrow_mut();
        writeln!(w, "{v}")
            .and_then(|_| w.flush())
            .map_err(|e| ExecError::Log(e.to_string()))
    }

    fn require_root(&self) -> Result<(), ExecError> {
        if self.dry_run || (self.is_root)() {
            Ok(())
        } else {
            Err(ExecError::NotRoot)
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(
        "Changing the system needs root privileges; run the installer as root (it does not use sudo for this). Nothing was written."
    )]
    NotRoot,
    #[error("The disks could not be read again for revalidation: {0}. Nothing was written.")]
    Rediscover(String),
    #[error("{0}. Nothing was written.")]
    Prepare(String),
    #[error("Step {index} ({label}) failed: {detail}\nRecovery: {recovery}")]
    StepFailed {
        index: usize,
        label: String,
        detail: String,
        recovery: String,
    },
    #[error("writing the execution log failed: {0}")]
    Log(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub phase: String,
    /// The plan digest (storage phase only).
    pub digest: Option<String>,
    pub steps: usize,
    pub dry_run: bool,
}

/// Execute a reviewed storage plan: digest check, root check, revalidation on
/// a fresh snapshot, then [`run_steps`] (`"storage"`) with each step's device
/// verification.
pub fn execute(p: &Plan, confirmed_digest: &str, ex: &Executor) -> Result<Report, ExecError> {
    let digest = p.digest();
    if confirmed_digest != digest {
        return Err(Refusal::DigestMismatch {
            confirmed: confirmed_digest.into(),
            actual: digest,
        }
        .into());
    }
    ex.require_root()?;
    let rediscover = ex
        .rediscover
        .ok_or_else(|| ExecError::Prepare("no way to read the disks again was given".into()))?;
    let fresh = rediscover().map_err(|e| ExecError::Rediscover(format!("{e:#}")))?;
    if let Err(r) = revalidate(p, &fresh) {
        ex.emit(json!({"event": "refused", "digest": digest, "reason": r.to_string()}))?;
        return Err(r.into());
    }
    let list = steps(p);
    ex.emit(json!({
        "event": "plan",
        "digest": digest,
        "steps": list.len(),
        "dry_run": ex.dry_run,
    }))?;
    let mut report = run_steps("storage", &list, ex)?;
    report.digest = Some(digest);
    Ok(report)
}

fn checks_desc(s: &Step) -> serde_json::Value {
    json!(
        s.checks
            .iter()
            .map(DeviceCheck::describe)
            .collect::<Vec<_>>()
    )
}

/// Run `steps` in order as one phase (`"storage"`, `"pacstrap"`, ...):
/// resolve every program and secret first, then for each step verify its
/// devices, run it, and stop at the first failure (or cancellation) with that
/// step's recovery note. Every event is one JSON line in the log; secrets
/// appear only as `<secret:name>`.
pub fn run_steps(phase: &str, list: &[Step], ex: &Executor) -> Result<Report, ExecError> {
    ex.require_root()?;
    ex.emit(json!({
        "event": "phase",
        "phase": phase,
        "steps": list.len(),
        "dry_run": ex.dry_run,
    }))?;

    if ex.dry_run {
        for (i, s) in list.iter().enumerate() {
            ex.emit(json!({
                "event": "dry-run",
                "phase": phase,
                "index": i,
                "label": s.label,
                "argv": argv(s),
                "stdin": stdin_desc(&s.input),
                "checks": checks_desc(s),
            }))?;
        }
        ex.emit(json!({"event": "done", "phase": phase, "dry_run": true}))?;
        return Ok(Report {
            phase: phase.into(),
            digest: None,
            steps: list.len(),
            dry_run: true,
        });
    }

    // Resolve every program and secret before the first command.
    let mut cmds = Vec::with_capacity(list.len());
    for s in list {
        let c = s
            .to_cmd(ex.resolve, &ex.secrets)
            .map_err(|e| ExecError::Prepare(format!("{e:#}")))?;
        cmds.push(c);
    }

    for (i, (s, cmd)) in list.iter().zip(cmds).enumerate() {
        let fail = |detail: String| -> Result<Report, ExecError> {
            ex.emit(json!({
                "event": "step-failed",
                "phase": phase,
                "index": i,
                "label": s.label,
                "detail": detail,
                "recovery": s.recovery,
            }))?;
            Err(ExecError::StepFailed {
                index: i,
                label: s.label.clone(),
                detail,
                recovery: s.recovery.clone(),
            })
        };
        if ex.cancel.is_cancelled() {
            return fail(format!("cancelled before {} started", s.label));
        }
        for c in &s.checks {
            let verified = (ex.probe)(c, &ex.cancel)
                .map_err(|e| format!("{} could not be checked: {e:#}", c.path()))
                .and_then(|probe| verify_device(c, &probe).map_err(|r| r.to_string()));
            match verified {
                Ok(()) => ex.emit(json!({
                    "event": "verified",
                    "phase": phase,
                    "index": i,
                    "check": c.describe(),
                }))?,
                Err(detail) => {
                    return fail(format!("device check failed, step not run: {detail}"));
                }
            }
        }
        ex.emit(json!({
            "event": "step-start",
            "phase": phase,
            "index": i,
            "label": s.label,
            "argv": argv(s),
            "stdin": stdin_desc(&s.input),
        }))?;
        let mut log_err = None;
        let result = ex.runner.run(s, cmd, &ex.cancel, &mut |stream, line| {
            let r = ex.emit(json!({
                "event": "output",
                "phase": phase,
                "index": i,
                "stream": match stream { Stream::Stdout => "stdout", Stream::Stderr => "stderr" },
                "line": line,
            }));
            if let Err(e) = r {
                log_err.get_or_insert(e);
            }
        });
        if let Some(e) = log_err {
            return Err(e);
        }
        let outcome = match result {
            Ok(o) => o,
            Err(e) => Outcome {
                success: false,
                detail: format!("{e:#}"),
            },
        };
        if ex.cancel.is_cancelled() {
            return fail(format!("{} was cancelled", s.label));
        }
        if !outcome.success {
            return fail(outcome.detail);
        }
        ex.emit(json!({"event": "step-ok", "phase": phase, "index": i}))?;
    }
    ex.emit(json!({"event": "done", "phase": phase, "dry_run": false}))?;
    Ok(Report {
        phase: phase.into(),
        digest: None,
        steps: list.len(),
        dry_run: false,
    })
}

fn argv(s: &Step) -> Vec<String> {
    std::iter::once(s.program.clone())
        .chain(s.args.iter().cloned())
        .collect()
}

fn stdin_desc(i: &StepInput) -> serde_json::Value {
    match i {
        StepInput::None => serde_json::Value::Null,
        StepInput::Text(t) => json!(t),
        StepInput::Secret(name) => json!(format!("<secret:{name}>")),
    }
}
