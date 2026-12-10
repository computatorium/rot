use std::io::Write;
use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use rot_core::cli::emit;
use rot_core::fmt::{Stream, Table, bytes};
use rot_sys::fsutil;
use serde::Serialize;

use super::{Ctx, Target, entry_id_any};

const FILE_MODE: u32 = 0o600;

#[derive(Args)]
pub struct Attachments {
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// List an entry's attachments with their sizes
    Ls(Target),
    /// Write one attachment to a file, or to stdout when it is not a terminal
    Get(Get),
}

#[derive(Args)]
pub struct Get {
    #[command(flatten)]
    target: Target,
    #[arg(value_name = "NAME")]
    name: String,
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    #[arg(long, requires = "out")]
    force: bool,
}

#[derive(Serialize)]
struct Row {
    name: String,
    size: usize,
}

pub fn run(ctx: &Ctx, a: &Attachments) -> Result<()> {
    let session = ctx.session()?;
    match &a.command {
        Sub::Ls(target) => {
            let id = entry_id_any(&session, &target.reference())?;
            let Some(detail) = session.detail(id) else {
                bail!("no such entry");
            };
            let rows: Vec<Row> = detail
                .attachment_list
                .iter()
                .map(|f| Row {
                    name: f.name.clone(),
                    size: f.size,
                })
                .collect();
            emit(ctx.json(), &rows, |rows| {
                let mut table = Table::new(&["NAME", "SIZE"]).numeric(1);
                for r in rows {
                    table.row([r.name.clone(), bytes(r.size as u64)]);
                }
                if !table.is_empty() {
                    let _ = table.print_stdout();
                }
            })
        }
        Sub::Get(g) => {
            let id = entry_id_any(&session, &g.target.reference())?;
            let Some(data) = session.attachment(id, &g.name) else {
                bail!("the entry has no attachment named {}", g.name);
            };
            match &g.out {
                Some(path) => {
                    if path.exists() && !g.force {
                        bail!(
                            "{} already exists; pass --force to replace it",
                            path.display()
                        );
                    }
                    fsutil::atomic_write(path, &data, FILE_MODE)?;
                    eprintln!("Wrote {} to {}", g.name, path.display());
                }
                None => {
                    if Stream::Stdout.is_tty() {
                        bail!(
                            "refusing to write an attachment to the terminal; pass --out FILE or redirect stdout"
                        );
                    }
                    let mut out = std::io::stdout().lock();
                    out.write_all(&data)?;
                    out.flush()?;
                }
            }
            Ok(())
        }
    }
}
