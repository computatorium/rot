//! Terminal conventions shared by every command: JSON or human output,
//! confirmation (never without a terminal), the exit-code classes and
//! running previewed [`Step`]s.

use std::io::{IsTerminal, Write};

use anyhow::Result;
use rot_core::step::Step;

/// A usage or diagnosed error: exit status 2 instead of 1.
#[derive(Debug)]
pub struct Usage(pub String);

impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Usage {}

/// Return a [`Usage`] error (exit status 2).
macro_rules! usage {
    ($($t:tt)*) => {
        return Err(anyhow::Error::new($crate::ui::Usage(format!($($t)*))))
    };
}
pub(crate) use usage;

/// Print `value` as JSON or through `human`.
pub fn emit<T: serde::Serialize>(json: bool, value: &T, human: impl FnOnce(&T)) -> Result<()> {
    if json {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, value)?;
        writeln!(out)?;
    } else {
        human(value);
    }
    Ok(())
}

pub fn terminal() -> bool {
    std::io::stdin().is_terminal()
}

/// Ask a yes/no question (default no). `yes` answers it in advance; with
/// neither `yes` nor a terminal this is a usage error, never a silent yes.
pub fn confirm(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !terminal() {
        usage!("{question} — refusing without a terminal; pass --yes to proceed");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(matches!(s.trim(), "y" | "Y" | "yes"))
}

/// A pacman transaction from the terminal: pacman asks for confirmation
/// itself, so without a terminal it needs `--yes` (then `--noconfirm`).
pub fn transact(t: &rot_core::pacman::Transaction, yes: bool) -> Result<()> {
    if !yes && !terminal() {
        usage!("package changes need a terminal to confirm; pass --yes to proceed without one");
    }
    t.run(yes)
}

/// Print steps exactly as they will run.
pub fn show_steps(steps: &[Step], yes: bool) {
    for s in steps {
        eprintln!("  {:<44} {}", s.what, s.display(yes));
    }
}

/// Preview, confirm and run steps in order; stops at the first failure.
/// Returns false if the user declined.
pub fn run_steps(question: &str, steps: &[Step], yes: bool, dry_run: bool) -> Result<bool> {
    show_steps(steps, yes);
    if dry_run {
        eprintln!("(dry run: nothing was changed)");
        return Ok(false);
    }
    if steps.iter().any(|s| s.needs_terminal(yes)) && !terminal() {
        usage!("this needs a terminal (it asks questions while it runs)");
    }
    if !confirm(question, yes)? {
        eprintln!("Nothing was changed.");
        return Ok(false);
    }
    for s in steps {
        eprintln!("Running: {}", s.display(yes));
        s.run(yes)?;
    }
    Ok(true)
}

/// Run a read-only step that may need root (snapper): sudo asks on the
/// terminal if it must; without one it must not need a password.
pub fn query(step: &Step) -> Result<String> {
    if step.root && !rot_sys::tools::is_root() {
        eprintln!("Running: {}", step.display(false));
        if terminal() {
            // Let sudo ask for the password once, then capture.
            let validate = Step::new("", ["true"]).root();
            validate.run(false)?;
        }
    }
    step.capture()
}
