use anyhow::Result;
use clap::Args;
use rot_core::cli::emit;
use rot_core::fmt::Table;
use rot_vault::health::{HealthOptions, HealthReport};
use rot_vault::paths;
use rot_vault::strength;
use rot_vault::view::HealthFlags;
use serde::Serialize;

use super::Ctx;

#[derive(Args)]
pub struct Health {
    #[arg(long)]
    pwned: bool,
    #[arg(long, value_name = "DAYS")]
    old_days: Option<u32>,
}

#[derive(Serialize)]
struct Issue {
    id: String,
    path: String,
    problems: Vec<&'static str>,
    strength: u8,
    pwned_count: u64,
}

#[derive(Serialize)]
struct Counts {
    checked: usize,
    weak: usize,
    reused: usize,
    old: usize,
    expired: usize,
    expiring: usize,
    pwned: usize,
    insecure: usize,
    no_2fa: usize,
}

#[derive(Serialize)]
struct Out {
    counts: Counts,
    issues: Vec<Issue>,
    pwned_error: Option<String>,
}

fn problems(f: &HealthFlags) -> Vec<&'static str> {
    [
        (f.weak, "weak"),
        (f.reused, "reused"),
        (f.old, "old"),
        (f.expired, "expired"),
        (f.expiring, "expiring"),
        (f.pwned, "pwned"),
        (f.insecure, "insecure"),
        (f.no_2fa, "no-2fa"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect()
}

fn output(r: &HealthReport) -> Out {
    Out {
        counts: Counts {
            checked: r.checked,
            weak: r.counts.weak,
            reused: r.counts.reused,
            old: r.counts.old,
            expired: r.counts.expired,
            expiring: r.counts.expiring,
            pwned: r.counts.pwned,
            insecure: r.counts.insecure,
            no_2fa: r.counts.no_2fa,
        },
        issues: r
            .items
            .iter()
            .map(|i| Issue {
                id: paths::id_hex(i.id),
                path: i.path.clone(),
                problems: problems(&i.flags),
                strength: i.score,
                pwned_count: i.pwned_count,
            })
            .collect(),
        pwned_error: r.pwned_error.clone(),
    }
}

pub fn run(ctx: &Ctx, a: &Health) -> Result<()> {
    let mut session = ctx.session()?;
    let mut opts = HealthOptions {
        pwned: a.pwned,
        ..HealthOptions::default()
    };
    if let Some(days) = a.old_days {
        opts.old_days = days;
    }
    let report = session.health(&opts);
    emit(ctx.json(), &output(&report), |o| {
        let c = &o.counts;
        println!(
            "{} entries checked: {} weak, {} reused, {} old, {} expired, {} expiring, {} pwned, {} insecure, {} without 2FA",
            c.checked,
            c.weak,
            c.reused,
            c.old,
            c.expired,
            c.expiring,
            c.pwned,
            c.insecure,
            c.no_2fa
        );
        if let Some(e) = &o.pwned_error {
            eprintln!("{e}");
        }
        let mut table = Table::new(&["PATH", "PROBLEMS", "STRENGTH"]);
        for i in &o.issues {
            table.row([
                i.path.clone(),
                i.problems.join(", "),
                strength::label(i.strength).to_string(),
            ]);
        }
        if !table.is_empty() {
            println!();
            let _ = table.print_stdout();
        }
    })
}
