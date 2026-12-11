use anyhow::Result;
use clap::ValueEnum;
use rot_core::cli::{self, confirm, terminal};
use rot_core::step::Step;
use rot_core::usage;

pub fn transact(t: &rot_core::pacman::Transaction, yes: bool) -> Result<()> {
    transact_news(t, yes, true).map(|_| ())
}

pub fn print_news(items: &[rot_core::news::Item]) {
    for i in items {
        println!("• {}\n  {}", i.title, i.link);
    }
}

fn news_accepted(yes: bool) -> Result<bool> {
    match rot_core::news::unread() {
        Ok(items) if !items.is_empty() => {
            print_news(&items);
            confirm(
                "Arch news was published since your last upgrade. Continue with the upgrade?",
                yes,
            )
        }
        Ok(_) => Ok(true),
        Err(e) => {
            eprintln!("rot: could not read Arch news: {e:#}");
            confirm(
                "Arch news could not be checked. Continue with the upgrade anyway?",
                yes,
            )
        }
    }
}

pub fn transact_news(t: &rot_core::pacman::Transaction, yes: bool, news: bool) -> Result<bool> {
    if news && matches!(t, rot_core::pacman::Transaction::Upgrade { .. }) && !news_accepted(yes)? {
        return Ok(false);
    }
    if !yes && !terminal() {
        usage!("package changes need a terminal to confirm; pass --yes to proceed without one");
    }
    t.run(yes)?;
    Ok(true)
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

#[derive(Clone, Copy, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

impl Switch {
    pub fn on(self) -> bool {
        matches!(self, Switch::On)
    }
}
