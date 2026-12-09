//! Revalidation and execution of a reviewed plan.
//!
//! [`execute`] refuses unless the confirmed digest equals the plan's digest
//! and a fresh snapshot still yields exactly the same plan. It resolves every
//! program before running anything, then runs the steps in order, writing one
//! JSON object per line to the log, and stops at the first failure.

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;

use rot_sys::cancel::CancelToken;
use rot_sys::process::{Cmd, Elevation, Stream};
use rot_sys::secret::Secret;
use serde_json::json;

use crate::discover::Snapshot;
use crate::plan::{DiskIdentity, Plan, plan};
use crate::refusal::Refusal;
use crate::steps::{Step, StepInput, steps};

/// Compare a reviewed plan with a fresh snapshot: disk identities, partition
/// tables, mount state, and the digest of the plan recomputed from the stored
/// request.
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

/// Everything execution needs from its environment.
pub struct Executor<'a> {
    /// Log commands only; run nothing (revalidation still happens).
    pub dry_run: bool,
    pub elevation: Elevation,
    pub passphrase: Option<Secret>,
    pub cancel: CancelToken,
    /// Produces a fresh snapshot for revalidation.
    pub rediscover: &'a dyn Fn() -> anyhow::Result<Snapshot>,
    pub runner: &'a dyn Runner,
    /// Program name -> absolute path (default: [`rot_sys::tools::find`]).
    pub resolve: &'a dyn Fn(&str) -> Option<PathBuf>,
    /// JSON-lines log.
    pub log: RefCell<&'a mut dyn Write>,
}

impl<'a> Executor<'a> {
    pub fn new(
        rediscover: &'a dyn Fn() -> anyhow::Result<Snapshot>,
        runner: &'a dyn Runner,
        log: &'a mut dyn Write,
    ) -> Self {
        Executor {
            dry_run: false,
            elevation: Elevation::None,
            passphrase: None,
            cancel: CancelToken::new(),
            rediscover,
            runner,
            resolve: &rot_sys::tools::find,
            log: RefCell::new(log),
        }
    }

    fn emit(&self, v: serde_json::Value) -> Result<(), ExecError> {
        let mut w = self.log.borrow_mut();
        writeln!(w, "{v}")
            .and_then(|_| w.flush())
            .map_err(|e| ExecError::Log(e.to_string()))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error(transparent)]
    Refused(#[from] Refusal),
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
    pub digest: String,
    pub steps: usize,
    pub dry_run: bool,
}

/// Execute a reviewed plan. See the module documentation.
pub fn execute(p: &Plan, confirmed_digest: &str, ex: &Executor) -> Result<Report, ExecError> {
    let digest = p.digest();
    if confirmed_digest != digest {
        return Err(Refusal::DigestMismatch {
            confirmed: confirmed_digest.into(),
            actual: digest,
        }
        .into());
    }
    let fresh = (ex.rediscover)().map_err(|e| ExecError::Rediscover(format!("{e:#}")))?;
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

    if ex.dry_run {
        for (i, s) in list.iter().enumerate() {
            ex.emit(json!({
                "event": "dry-run",
                "index": i,
                "label": s.label,
                "argv": argv(s),
                "stdin": stdin_desc(&s.input),
            }))?;
        }
        ex.emit(json!({"event": "done", "digest": digest, "dry_run": true}))?;
        return Ok(Report {
            digest,
            steps: list.len(),
            dry_run: true,
        });
    }

    // Resolve every program and check inputs before the first write.
    let needs_pass = list.iter().any(|s| s.input == StepInput::Passphrase);
    if needs_pass && ex.passphrase.as_ref().is_none_or(Secret::is_empty) {
        return Err(ExecError::Prepare(
            "the plan encrypts the root partition but no passphrase was given".into(),
        ));
    }
    let mut cmds = Vec::with_capacity(list.len());
    for s in &list {
        let c = s
            .to_cmd(ex.resolve, ex.elevation, ex.passphrase.as_ref())
            .map_err(|e| ExecError::Prepare(format!("{e:#}")))?;
        cmds.push(c);
    }

    for (i, (s, cmd)) in list.iter().zip(cmds).enumerate() {
        ex.emit(json!({
            "event": "step-start",
            "index": i,
            "label": s.label,
            "argv": argv(s),
            "stdin": stdin_desc(&s.input),
        }))?;
        let mut log_err = None;
        let result = ex.runner.run(s, cmd, &ex.cancel, &mut |stream, line| {
            let r = ex.emit(json!({
                "event": "output",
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
        if !outcome.success || ex.cancel.is_cancelled() {
            let detail = if ex.cancel.is_cancelled() {
                format!("{} was cancelled", s.label)
            } else {
                outcome.detail
            };
            ex.emit(json!({
                "event": "step-failed",
                "index": i,
                "label": s.label,
                "detail": detail,
                "recovery": s.recovery,
            }))?;
            return Err(ExecError::StepFailed {
                index: i,
                label: s.label.clone(),
                detail,
                recovery: s.recovery.clone(),
            });
        }
        ex.emit(json!({"event": "step-ok", "index": i}))?;
    }
    ex.emit(json!({"event": "done", "digest": digest, "dry_run": false}))?;
    Ok(Report {
        digest,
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
        StepInput::Passphrase => json!("<passphrase>"),
    }
}
