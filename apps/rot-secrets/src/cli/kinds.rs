use anyhow::Result;
use clap::Args;
use rot_core::cli::emit;
use rot_core::usage;
use rot_vault::kinds::Kind;
use serde::Serialize;

use super::Ctx;

#[derive(Args)]
pub struct Kinds {}

#[derive(Serialize)]
struct FieldRow {
    name: &'static str,
    label: &'static str,
    control: &'static str,
    protected: bool,
}

#[derive(Serialize)]
struct KindRow {
    id: &'static str,
    label: &'static str,
    fields: Vec<FieldRow>,
}

pub fn parse(id: &str) -> Result<Kind> {
    match Kind::from_id(id) {
        Some(kind) => Ok(kind),
        None => {
            let ids: Vec<&str> = Kind::ALL.iter().map(|k| k.id()).collect();
            usage!("no such kind; the kinds are: {}", ids.join(", "))
        }
    }
}

pub fn run(ctx: &Ctx, _: &Kinds) -> Result<()> {
    let rows: Vec<KindRow> = Kind::ALL
        .iter()
        .map(|k| KindRow {
            id: k.id(),
            label: k.label(),
            fields: k
                .fields()
                .iter()
                .map(|f| FieldRow {
                    name: f.name,
                    label: f.label,
                    control: f.control.label(),
                    protected: f.protected,
                })
                .collect(),
        })
        .collect();
    emit(ctx.json(), &rows, |rows| {
        for row in rows {
            println!("{}  {}", row.id, row.label);
            for f in &row.fields {
                let hidden = if f.protected { ", hidden" } else { "" };
                println!("  {}  ({}{hidden})", f.name, f.control);
            }
        }
    })
}
