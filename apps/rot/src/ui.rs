//! `rot`'s use of the shared conventions in `rot_core::cli`: running
//! previewed [`Step`]s and pacman transactions.

use anyhow::Result;
use rot_core::cli::{self, confirm, terminal};
use rot_core::step::Step;
use rot_core::usage;

/// A pacman transaction from the terminal: pacman asks for confirmation
/// itself, so without a terminal it needs `--yes` (then `--noconfirm`).
pub fn transact(t: &rot_core::pacman::Transaction, yes: bool) -> Result<()> {
    if !yes && !terminal() {
        usage!("package changes need a terminal to confirm; pass --yes to proceed without one");
    }
    t.run(yes)
}

/// Print steps exactly as they will run (`[n/N] what`, then the command).
pub fn show_steps(steps: &[Step], yes: bool) {
    let rows: Vec<(&str, String)> = steps
        .iter()
        .map(|s| (s.what.as_str(), s.display(yes)))
        .collect();
    cli::preview(&rows);
}

/// Preview, confirm and run steps in order; stops at the first failure.
/// Returns false if nothing ran (a dry run or a declined question).
pub fn run_steps(question: &str, steps: &[Step], yes: bool, dry_run: bool) -> Result<bool> {
    show_steps(steps, yes);
    if dry_run {
        cli::dry_run_done();
        return Ok(false);
    }
    if steps.iter().any(|s| s.needs_terminal(yes)) && !terminal() {
        usage!("this needs a terminal (it asks questions while it runs)");
    }
    if !confirm(question, yes)? {
        cli::declined();
        return Ok(false);
    }
    for s in steps {
        eprintln!("Running: {}", s.display(yes));
        s.run(yes)?;
    }
    Ok(true)
}

/// Print a table to stdout (elided to the terminal width when it is one).
/// A write error here is a closed pipe; there is nothing useful to report.
pub fn print_table(t: &rot_core::fmt::Table) {
    let _ = t.print_stdout();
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
