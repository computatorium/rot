use anyhow::Result;
use rot_core::cli::{self, confirm, terminal};
use rot_core::step::Step;
use rot_core::usage;

pub fn transact(t: &rot_core::pacman::Transaction, yes: bool) -> Result<()> {
    if !yes && !terminal() {
        usage!("package changes need a terminal to confirm; pass --yes to proceed without one");
    }
    t.run(yes)
}

pub fn show_steps(steps: &[Step], yes: bool) {
    let rows: Vec<(&str, String)> = steps
        .iter()
        .map(|s| (s.what.as_str(), s.display(yes)))
        .collect();
    cli::preview(&rows);
}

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

pub fn print_table(t: &rot_core::fmt::Table) {
    let _ = t.print_stdout();
}

pub fn query(step: &Step) -> Result<String> {
    if step.root && !rot_sys::tools::is_root() {
        eprintln!("Running: {}", step.display(false));
        if terminal() {
            let validate = Step::new("", ["true"]).root();
            validate.run(false)?;
        }
    }
    step.capture()
}
