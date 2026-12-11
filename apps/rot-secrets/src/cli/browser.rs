use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use rot_core::cli::emit;
use serde::Serialize;

use super::{Ctx, save};

#[derive(Args)]
pub struct Browser {
    #[command(subcommand)]
    command: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// List the browsers connected for autofill and the sites each may fill
    List,
    /// Disconnect a browser; it must be approved again before it can fill
    Disconnect {
        /// The connection id shown by list
        id: String,
    },
}

#[derive(Serialize)]
struct Row {
    id: String,
    browser: String,
    extension: String,
    fingerprint: String,
    created: i64,
    sites: Vec<String>,
}

pub fn run(ctx: &Ctx, a: &Browser) -> Result<()> {
    let mut session = ctx.session()?;
    match &a.command {
        Sub::List => {
            let rows: Vec<Row> = session
                .browser_associations()
                .into_iter()
                .map(|b| Row {
                    fingerprint: b.fingerprint(),
                    id: b.id,
                    browser: b.browser,
                    extension: b.caller,
                    created: b.created,
                    sites: b.sites,
                })
                .collect();
            emit(ctx.json(), &rows, |rows| {
                for r in rows {
                    println!(
                        "{}  {}  {}  {}",
                        r.id,
                        r.browser,
                        r.fingerprint,
                        r.sites.join(", ")
                    );
                }
            })
        }
        Sub::Disconnect { id } => {
            if !session.browser_disconnect(id) {
                bail!("no browser is connected with the id {id}");
            }
            save(&mut session)?;
            eprintln!("Disconnected the browser");
            Ok(())
        }
    }
}
