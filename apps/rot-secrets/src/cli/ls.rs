use anyhow::Result;
use clap::Args;
use rot_core::cli::emit;
use rot_core::fmt::Table;
use rot_vault::paths;
use rot_vault::view::EntrySummary;

use super::{Ctx, Row};

#[derive(Args)]
pub struct Ls {
    folder: Option<String>,
    #[arg(long)]
    trash: bool,
}

#[derive(Args)]
pub struct Find {
    #[arg(required = true, num_args = 1.., value_name = "QUERY")]
    query: Vec<String>,
}

pub fn ls(ctx: &Ctx, a: &Ls) -> Result<()> {
    let session = ctx.session()?;
    let folder = a.folder.as_deref().map(paths::split).unwrap_or_default();
    let (entries, _) = session.summaries();
    let mut rows: Vec<&EntrySummary> = entries
        .iter()
        .filter(|e| e.in_trash == a.trash && e.group.starts_with(&folder))
        .collect();
    rows.sort_by_key(|e| e.path.to_lowercase());
    let rows: Vec<Row> = rows.into_iter().map(Row::from).collect();
    emit(ctx.json(), &rows, |rows| {
        for r in rows {
            println!("{}", r.path);
        }
    })
}

pub fn find(ctx: &Ctx, a: &Find) -> Result<()> {
    let session = ctx.session()?;
    let (entries, _) = session.summaries();
    let rows: Vec<Row> = session
        .search(&a.query.join(" "))
        .into_iter()
        .filter_map(|id| entries.iter().find(|e| e.id == id))
        .map(Row::from)
        .collect();
    emit(ctx.json(), &rows, |rows| {
        let mut table = Table::new(&["PATH", "USER", "URL"]);
        for r in rows {
            table.row([
                r.path.clone(),
                r.username.clone(),
                r.urls.first().cloned().unwrap_or_default(),
            ]);
        }
        if !table.is_empty() {
            let _ = table.print_stdout();
        }
    })
}
