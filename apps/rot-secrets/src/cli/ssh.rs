use anyhow::{Result, anyhow};
use clap::{Args, Subcommand};
use rot_core::cli::emit;
use rot_kdbx::keeagent::Location;
use rot_vault::agent::Client;
use rot_vault::paths;
use serde::Serialize;

use super::{Ctx, Target, entry_id};

#[derive(Args)]
pub struct Ssh {
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// List entries that carry a key for the SSH agent
    List,
    /// Load an entry's key into the running SSH agent
    Add(Target),
    /// Remove an entry's key from the running SSH agent
    Remove(Target),
}

#[derive(Serialize)]
struct Row {
    id: String,
    path: String,
    fingerprint: Option<String>,
    loaded: bool,
    encrypted: bool,
    allowed: bool,
    add_at_open: bool,
    remove_at_close: bool,
    confirm: bool,
    lifetime: Option<u32>,
    location: String,
}

pub fn run(ctx: &Ctx, a: &Ssh) -> Result<()> {
    let session = ctx.session()?;
    match &a.command {
        Sub::List => {
            let loaded = Client::connect()
                .and_then(|mut c| c.fingerprints())
                .unwrap_or_default();
            let rows: Vec<Row> = session
                .ssh_entries()
                .into_iter()
                .map(|e| Row {
                    id: paths::id_hex(e.id),
                    path: e.path,
                    loaded: e.fingerprint.as_ref().is_some_and(|f| loaded.contains(f)),
                    fingerprint: e.fingerprint,
                    encrypted: e.encrypted,
                    allowed: e.settings.allow_use,
                    add_at_open: e.settings.add_at_open,
                    remove_at_close: e.settings.remove_at_close,
                    confirm: e.settings.confirm,
                    lifetime: e.settings.lifetime,
                    location: match e.settings.location {
                        Location::Attachment(name) => format!("attachment {name}"),
                        Location::File(path) => format!("file {path}"),
                    },
                })
                .collect();
            emit(ctx.json(), &rows, |rows| {
                for r in rows {
                    let state = if r.loaded { "loaded" } else { "not loaded" };
                    println!(
                        "{}  {}  {}  {state}",
                        r.id,
                        r.path,
                        r.fingerprint.as_deref().unwrap_or("-")
                    );
                }
            })
        }
        Sub::Add(target) => {
            let id = entry_id(&session, &target.reference())?;
            let key = session.ssh_key(id)?;
            Client::connect()?.add(&key)?;
            eprintln!("Loaded the key into the SSH agent");
            Ok(())
        }
        Sub::Remove(target) => {
            let id = entry_id(&session, &target.reference())?;
            let public = session
                .ssh_entries()
                .into_iter()
                .find(|e| e.id == id)
                .and_then(|e| e.public)
                .ok_or_else(|| anyhow!("the entry's key cannot be read"))?;
            Client::connect()?.remove(&public)?;
            eprintln!("Removed the key from the SSH agent");
            Ok(())
        }
    }
}
