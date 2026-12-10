use std::io::Write;
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use clap::Args;
use rot_core::cli::emit;
use rot_core::usage;
use rot_sys::cancel::CancelToken;
use rot_vault::interchange::{self, Format, Mapping};
use rot_vault::paths;
use serde::Serialize;

use super::Ctx;

#[derive(Args)]
pub struct Import {
    file: PathBuf,
    #[arg(
        long,
        value_name = "FORMAT",
        help = "keepass-xml, keepass-csv, bitwarden-json, bitwarden-csv, 1pux, 1password-csv, chrome-csv, firefox-csv, safari-csv, pass or csv; detected when omitted"
    )]
    format: Option<String>,
    #[arg(long, value_name = "FOLDER")]
    into: Option<String>,
    #[arg(
        long,
        value_name = "COLUMNS",
        help = "for --format csv: one name per column from title, username, password, url, notes, totp, folder, tags, favourite, fields, skip or field:NAME"
    )]
    columns: Option<String>,
    #[arg(long, requires = "columns")]
    no_header: bool,
}

#[derive(Serialize)]
struct Done {
    format: &'static str,
    added: usize,
    duplicates: usize,
    attachments: usize,
    failed: Vec<String>,
}

fn choose(a: &Import) -> Result<Format> {
    match a.format.as_deref() {
        Some("csv") => {
            let Some(spec) = &a.columns else {
                usage!("--format csv needs --columns");
            };
            Ok(Format::GenericCsv(Mapping::parse(spec, !a.no_header)?))
        }
        Some(name) => match Format::from_name(name) {
            Some(fmt) => Ok(fmt),
            None => usage!(
                "unknown format {name:?}; use one of {}",
                Format::NAMES.join(", ")
            ),
        },
        None => match interchange::detect(&a.file) {
            Some(fmt) => Ok(fmt),
            None => usage!(
                "the format of {} is not recognised; pass --format",
                a.file.display()
            ),
        },
    }
}

pub fn run(ctx: &Ctx, a: &Import) -> Result<()> {
    let fmt = choose(a)?;
    let cancel = CancelToken::new();
    cancel.install_signal_handler()?;
    let imported = interchange::import_with_progress(&fmt, &a.file, &cancel, &mut |done, total| {
        if matches!(fmt, Format::Pass) {
            eprint!("\rDecrypting {done}/{total}");
            if done == total {
                eprintln!();
            }
            let _ = std::io::stderr().flush();
        }
    })
    .map_err(|e| anyhow!("{}: {e}", a.file.display()))?;
    let into = a.into.as_deref().map(paths::split).unwrap_or_default();
    let mut session = ctx.session()?;
    let report = interchange::apply(&mut session, imported, into);
    if report.added > 0 {
        super::save(&mut session)?;
    }
    let out = Done {
        format: fmt.name(),
        added: report.added,
        duplicates: report.duplicates,
        attachments: report.attachments,
        failed: report.failed,
    };
    emit(ctx.json(), &out, |d| {
        println!(
            "Imported {} entries ({}), skipped {} duplicates, kept {} attachments",
            d.added, d.format, d.duplicates, d.attachments
        );
        for problem in &d.failed {
            eprintln!("rot-secrets: {problem}");
        }
    })
}
