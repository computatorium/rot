//! `rot doctor` and `rot repair`: the front end of `rot_core::health`.

use anyhow::Result;
use rot_core::health::{self, Context, Finding, Severity};
use serde::Serialize;

use crate::ui::{self, emit, usage};

fn context(offline: bool) -> Context {
    Context {
        config: crate::sys::load_config()
            .map(|_| ())
            .map_err(|e| format!("{e:#}")),
        online: !offline,
    }
}

fn tag(s: Severity) -> &'static str {
    match s {
        Severity::Ok => "  ok  ",
        Severity::Notice => "notice",
        Severity::Warning => " warn ",
        Severity::Error => "ERROR ",
    }
}

fn print_finding(f: &Finding) {
    println!("[{}] {:<16} {}", tag(f.severity), f.check, f.problem);
    if f.severity != Severity::Ok {
        println!("         {:<16} → {}", "", f.consequence);
        println!("         {:<16} fix: {}", "", f.remedy);
        if f.fix.is_some() {
            println!("         {:<16} `rot repair {}` can do this", "", f.check);
        }
    }
}

pub fn doctor(json: bool, offline: bool) -> Result<()> {
    let findings = health::run(&context(offline));
    emit(json, &findings, |fs| fs.iter().for_each(print_finding))?;
    if health::worst(&findings) == Severity::Error {
        usage!("problems found (marked ERROR above)");
    }
    Ok(())
}

#[derive(Serialize)]
struct Outcome<'a> {
    check: &'a str,
    /// planned, declined, resolved, fixed, still-failing, failed
    result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    finding: &'a Finding,
}

pub fn repair(json: bool, yes: bool, only: &[String], dry_run: bool, offline: bool) -> Result<()> {
    let known: Vec<&str> = health::check_ids().collect();
    if let Some(bad) = only.iter().find(|c| !known.contains(&c.as_str())) {
        usage!("unknown check {bad:?}; checks: {}", known.join(" "));
    }
    let cx = context(offline);
    let findings = health::run(&cx);
    let selected: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.severity != Severity::Ok)
        .filter(|f| only.is_empty() || only.iter().any(|c| c == f.check))
        .collect();
    let (fixable, manual): (Vec<&Finding>, Vec<&Finding>) =
        selected.into_iter().partition(|f| f.fix.is_some());
    if !json {
        for f in &manual {
            eprintln!(
                "{}: {} — no automatic repair; {}",
                f.check, f.problem, f.remedy
            );
        }
        if fixable.is_empty() {
            eprintln!("Nothing to repair automatically.");
        }
    }
    if !dry_run && !yes && !fixable.is_empty() && !ui::terminal() {
        usage!(
            "repairs need a terminal to confirm; use --dry-run to see them or --yes to run them"
        );
    }
    let mut outcomes = Vec::new();
    let mut failed = false;
    for f in fixable {
        let Some(fix) = &f.fix else { continue };
        if !json {
            eprintln!("\n{}: {}\n  {}:", f.check, f.problem, fix.summary);
        }
        let mut out = Outcome {
            check: f.check,
            result: "planned",
            error: None,
            finding: f,
        };
        if dry_run {
            if !json {
                ui::show_steps(&fix.steps, yes);
            }
            outcomes.push(out);
            continue;
        }
        // The system may have changed since the scan (or an earlier repair
        // fixed this too): check again right before acting.
        let fresh = health::run_one(f.check, &cx);
        if fresh.as_ref().is_none_or(|n| n.severity == Severity::Ok) {
            if !json {
                eprintln!("  already resolved; nothing to do");
            }
            out.result = "resolved";
            outcomes.push(out);
            continue;
        }
        let steps = fresh
            .as_ref()
            .and_then(|n| n.fix.as_ref())
            .map_or(&fix.steps, |x| &x.steps);
        match ui::run_steps(&format!("Repair {}?", f.check), steps, yes, false) {
            Ok(false) => out.result = "declined",
            Ok(true) => {
                let after = health::run_one(f.check, &cx);
                out.result = if after
                    .is_some_and(|a| a.severity < f.severity || a.severity == Severity::Ok)
                {
                    "fixed"
                } else {
                    failed = true;
                    "still-failing"
                };
                if !json {
                    eprintln!("  {}", out.result);
                }
            }
            Err(e) => {
                if e.downcast_ref::<ui::Usage>().is_some() {
                    return Err(e);
                }
                failed = true;
                if !json {
                    eprintln!("  failed: {e:#}");
                }
                out.result = "failed";
                out.error = Some(format!("{e:#}"));
            }
        }
        outcomes.push(out);
    }
    if json {
        emit(true, &outcomes, |_| {})?;
    } else if dry_run {
        eprintln!("\n(dry run: nothing was changed)");
    }
    if failed {
        anyhow::bail!("some repairs did not succeed (see above)");
    }
    Ok(())
}
