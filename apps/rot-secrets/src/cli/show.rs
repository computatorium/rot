use anyhow::Result;
use clap::Args;
use rot_core::cli::emit;
use rot_core::fmt::{datetime, kv};
use rot_vault::paths;
use rot_vault::view::{EntryDetail, PASSWORD};
use serde::Serialize;

use super::{Ctx, Target, entry_id_any};

const MASK: &str = "********";

#[derive(Args)]
pub struct Show {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    reveal: bool,
}

#[derive(Serialize)]
struct Field {
    name: String,
    protected: bool,
    value: Option<String>,
}

#[derive(Serialize)]
struct Shown {
    id: String,
    path: String,
    title: String,
    username: String,
    password: Option<String>,
    url: String,
    urls: Vec<String>,
    notes: String,
    tags: Vec<String>,
    favourite: bool,
    totp: bool,
    fields: Vec<Field>,
    attachments: Vec<String>,
    created: i64,
    modified: i64,
    expires: Option<i64>,
    history: usize,
}

fn shown(d: &EntryDetail, password: Option<String>, fields: Vec<Field>) -> Shown {
    let s = &d.summary;
    Shown {
        id: paths::id_hex(s.id),
        path: s.path.clone(),
        title: s.title.clone(),
        username: s.username.clone(),
        password,
        url: d.url.clone(),
        urls: s.urls.clone(),
        notes: d.notes.clone(),
        tags: s.tags.clone(),
        favourite: s.favourite,
        totp: s.has_totp,
        fields,
        attachments: d.attachment_list.iter().map(|a| a.name.clone()).collect(),
        created: d.created,
        modified: s.modified,
        expires: s.expires,
        history: d.history.len(),
    }
}

pub fn run(ctx: &Ctx, a: &Show) -> Result<()> {
    let session = ctx.session()?;
    let id = entry_id_any(&session, &a.target.reference())?;
    let Some(detail) = session.detail(id) else {
        anyhow::bail!("no such entry");
    };
    let reveal = |name: &str| session.reveal(id, name).map(|s| s.expose().to_string());
    let password = if !detail.has_password {
        None
    } else if a.reveal {
        reveal(PASSWORD)
    } else {
        Some(MASK.to_string())
    };
    let fields: Vec<Field> = detail
        .fields
        .iter()
        .map(|f| Field {
            name: f.name.clone(),
            protected: f.protected,
            value: match (&f.value, f.protected) {
                (Some(v), _) => Some(v.clone()),
                (None, true) if a.reveal => reveal(&f.name),
                (None, _) => Some(MASK.to_string()),
            },
        })
        .collect();
    let out = shown(&detail, password, fields);
    emit(ctx.json(), &out, |s| {
        let mut pairs: Vec<(String, String)> = vec![
            ("Path".into(), s.path.clone()),
            ("Id".into(), s.id.clone()),
            ("Username".into(), s.username.clone()),
        ];
        if let Some(p) = &s.password {
            pairs.push(("Password".into(), p.clone()));
        }
        for url in &s.urls {
            pairs.push(("URL".into(), url.clone()));
        }
        if s.totp {
            pairs.push(("One-time password".into(), "yes (rot-secrets totp)".into()));
        }
        if !s.tags.is_empty() {
            pairs.push(("Tags".into(), s.tags.join(", ")));
        }
        if s.favourite {
            pairs.push(("Favourite".into(), "yes".into()));
        }
        for f in &s.fields {
            pairs.push((f.name.clone(), f.value.clone().unwrap_or_default()));
        }
        for name in &s.attachments {
            pairs.push(("Attachment".into(), name.clone()));
        }
        pairs.push(("Modified".into(), datetime(s.modified)));
        if let Some(at) = s.expires {
            pairs.push(("Expires".into(), datetime(at)));
        }
        print!("{}", kv(&pairs));
        if !s.notes.is_empty() {
            println!("\n{}", s.notes);
        }
    })
}
