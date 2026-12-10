use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use rot_core::cli::emit;
use rot_core::fmt::{Table, datetime, kv};
use rot_vault::paths;
use rot_vault::view::{self, FieldView};
use serde::Serialize;

use super::{Ctx, Target, entry_id_any};

const MASK: &str = "********";

#[derive(Args)]
pub struct History {
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// List an entry's earlier versions, newest first
    Ls(Target),
    /// Show one earlier version of an entry
    Show(ShowItem),
}

#[derive(Args)]
pub struct ShowItem {
    #[command(flatten)]
    target: Target,
    #[arg(value_name = "INDEX")]
    index: usize,
    #[arg(long)]
    reveal: bool,
}

#[derive(Serialize)]
struct Row {
    index: usize,
    modified: i64,
    changed: Vec<String>,
}

#[derive(Serialize)]
struct Field {
    name: String,
    value: Option<String>,
}

#[derive(Serialize)]
struct Item {
    id: String,
    index: usize,
    modified: i64,
    title: String,
    username: String,
    password: Option<String>,
    url: String,
    tags: Vec<String>,
    notes: String,
    fields: Vec<Field>,
}

pub fn run(ctx: &Ctx, a: &History) -> Result<()> {
    let session = ctx.session()?;
    match &a.command {
        Sub::Ls(target) => {
            let id = entry_id_any(&session, &target.reference())?;
            let Some(detail) = session.detail(id) else {
                bail!("no such entry");
            };
            let rows: Vec<Row> = detail
                .history
                .iter()
                .map(|h| Row {
                    index: h.index,
                    modified: h.modified,
                    changed: h.changed.clone(),
                })
                .collect();
            emit(ctx.json(), &rows, |rows| {
                let mut table = Table::new(&["INDEX", "MODIFIED", "CHANGED"]).numeric(0);
                for r in rows {
                    table.row([
                        r.index.to_string(),
                        datetime(r.modified),
                        r.changed.join(", "),
                    ]);
                }
                if !table.is_empty() {
                    let _ = table.print_stdout();
                }
            })
        }
        Sub::Show(s) => {
            let id = entry_id_any(&session, &s.target.reference())?;
            let Some(detail) = session.detail(id) else {
                bail!("no such entry");
            };
            let Some(modified) = detail
                .history
                .iter()
                .find(|h| h.index == s.index)
                .map(|h| h.modified)
            else {
                bail!("the entry has no history item {}", s.index);
            };
            let Some(draft) = session.revision(id, s.index) else {
                bail!("the entry has no history item {}", s.index);
            };
            let masked = |secret: &str| -> Option<String> {
                (!secret.is_empty()).then(|| {
                    if s.reveal {
                        secret.to_string()
                    } else {
                        MASK.to_string()
                    }
                })
            };
            let fields: Vec<Field> = view::field_views(&draft.custom)
                .into_iter()
                .map(|FieldView { name, value, .. }| {
                    let value = match value {
                        Some(v) => Some(v),
                        None => draft
                            .custom
                            .iter()
                            .find(|(k, _)| *k == name)
                            .and_then(|(_, v)| masked(v.as_str())),
                    };
                    Field { name, value }
                })
                .collect();
            let out = Item {
                id: paths::id_hex(id),
                index: s.index,
                modified,
                title: draft.title.clone(),
                username: draft.username.clone(),
                password: masked(draft.password.expose()),
                url: draft.url.clone(),
                tags: draft.tags.clone(),
                notes: draft.notes.clone(),
                fields,
            };
            emit(ctx.json(), &out, |o| {
                let mut pairs: Vec<(String, String)> = vec![
                    ("Id".into(), o.id.clone()),
                    ("Item".into(), o.index.to_string()),
                    ("Modified".into(), datetime(o.modified)),
                    ("Title".into(), o.title.clone()),
                    ("Username".into(), o.username.clone()),
                ];
                if let Some(p) = &o.password {
                    pairs.push(("Password".into(), p.clone()));
                }
                if !o.url.is_empty() {
                    pairs.push(("URL".into(), o.url.clone()));
                }
                if !o.tags.is_empty() {
                    pairs.push(("Tags".into(), o.tags.join(", ")));
                }
                for f in &o.fields {
                    pairs.push((f.name.clone(), f.value.clone().unwrap_or_default()));
                }
                print!("{}", kv(&pairs));
                if !o.notes.is_empty() {
                    println!("\n{}", o.notes);
                }
            })
        }
    }
}
