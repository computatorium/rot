use anyhow::{Result, bail};
use clap::Args;
use rot_core::cli::{confirm, declined, emit};
use rot_core::fmt::now;
use rot_core::usage;
use rot_kdbx::Value;
use rot_vault::edit::{Applied, Edit as Change, EntryDraft};
use rot_vault::{Resolve, Session, paths};
use serde::Serialize;

use super::unlock::{ask_new, ask_once};
use super::{Ctx, Target, entry_id, generate};

#[derive(Args)]
struct Fields {
    #[arg(long)]
    username: Option<String>,
    #[arg(long)]
    url: Option<String>,
    #[arg(long)]
    notes: Option<String>,
    #[arg(long = "tag", value_name = "TAG")]
    tags: Vec<String>,
    #[arg(long = "field", value_name = "NAME=VALUE")]
    custom: Vec<String>,
    #[arg(long)]
    totp: bool,
    #[arg(long)]
    favourite: bool,
}

#[derive(Args)]
struct Source {
    #[arg(long)]
    generate: bool,
    #[arg(long, value_name = "NAME", requires = "generate")]
    preset: Option<String>,
}

#[derive(Args)]
pub struct Add {
    path: String,
    #[command(flatten)]
    fields: Fields,
    #[command(flatten)]
    source: Source,
}

#[derive(Args)]
pub struct Edit {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    title: Option<String>,
    #[command(flatten)]
    fields: Fields,
    #[arg(long = "untag", value_name = "TAG")]
    untags: Vec<String>,
    #[arg(long = "unfield", value_name = "NAME")]
    uncustom: Vec<String>,
    #[arg(long, conflicts_with = "totp")]
    no_totp: bool,
    #[arg(long, conflicts_with = "favourite")]
    no_favourite: bool,
    #[arg(long, conflicts_with = "generate")]
    password: bool,
    #[command(flatten)]
    source: Source,
}

#[derive(Args)]
pub struct Rm {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    permanent: bool,
    #[arg(short = 'y', long)]
    yes: bool,
}

#[derive(Args)]
pub struct Mv {
    source: String,
    dest: String,
}

#[derive(Args)]
pub struct Mkdir {
    path: String,
}

#[derive(Serialize)]
struct Added {
    id: String,
    path: String,
}

fn is_folder(session: &Session, names: &[String]) -> bool {
    session.summaries().1.iter().any(|g| g.path == names)
}

fn merge_fields(draft: &mut EntryDraft, f: &Fields) -> Result<()> {
    if let Some(v) = &f.username {
        draft.username.clone_from(v);
    }
    if let Some(v) = &f.url {
        draft.url.clone_from(v);
    }
    if let Some(v) = &f.notes {
        draft.notes.clone_from(v);
    }
    for tag in &f.tags {
        if !draft.tags.contains(tag) {
            draft.tags.push(tag.clone());
        }
    }
    for pair in &f.custom {
        let Some((name, value)) = pair.split_once('=') else {
            usage!("--field needs NAME=VALUE, not {pair:?}");
        };
        let value = Value::Plain(value.to_string());
        match draft.custom.iter_mut().find(|(k, _)| k == name) {
            Some((_, v)) => *v = value,
            None => draft.custom.push((name.to_string(), value)),
        }
    }
    if f.totp {
        draft.otp = Some(ask_once("One-time password secret or otpauth URI: ")?);
    }
    if f.favourite {
        draft.favourite = true;
    }
    Ok(())
}

pub fn add(ctx: &Ctx, a: Add) -> Result<()> {
    let names = paths::split(&a.path);
    let Some((title, group)) = names.split_last() else {
        usage!("an entry needs a path such as web/example");
    };
    let mut session = ctx.session()?;
    let full = paths::path_of(group, title);
    if session
        .summaries()
        .0
        .iter()
        .any(|e| e.path == full && !e.in_trash)
    {
        bail!("{full} already exists; use edit to change it");
    }
    let mut draft = EntryDraft {
        title: title.clone(),
        ..EntryDraft::default()
    };
    merge_fields(&mut draft, &a.fields)?;
    draft.password = if a.source.generate {
        generate::make(ctx, a.source.preset.as_deref())?.secret
    } else {
        ask_new("Entry password: ")?
    };
    let applied = session.apply(
        Change::Create {
            group: group.to_vec(),
            draft,
        },
        now(),
    )?;
    session.save()?;
    let Applied::Created(id) = applied else {
        bail!("the entry was not created");
    };
    let out = Added {
        id: paths::id_hex(id),
        path: full,
    };
    emit(ctx.json(), &out, |a| eprintln!("Added {}", a.path))
}

pub fn edit(ctx: &Ctx, a: Edit) -> Result<()> {
    let mut session = ctx.session()?;
    let id = entry_id(&session, &a.target.reference())?;
    let Some(mut draft) = session.draft(id) else {
        bail!("no such entry");
    };
    if let Some(t) = &a.title {
        draft.title.clone_from(t);
    }
    merge_fields(&mut draft, &a.fields)?;
    draft.tags.retain(|t| !a.untags.contains(t));
    draft.custom.retain(|(k, _)| !a.uncustom.contains(k));
    if a.no_totp {
        draft.otp = None;
    }
    if a.no_favourite {
        draft.favourite = false;
    }
    if a.source.generate {
        draft.password = generate::make(ctx, a.source.preset.as_deref())?.secret;
    } else if a.password {
        draft.password = ask_new("New entry password: ")?;
    }
    session.apply(Change::Update { id, draft }, now())?;
    session.save()?;
    eprintln!("Saved");
    Ok(())
}

pub fn rm(ctx: &Ctx, a: &Rm) -> Result<()> {
    let mut session = ctx.session()?;
    let reference = a.target.reference();
    let names = paths::split(&reference);
    if !reference.starts_with("id:")
        && session.resolve(&reference) == Resolve::Missing
        && is_folder(&session, &names)
    {
        if a.permanent {
            usage!("--permanent works on entries; folders go to the trash");
        }
        if !confirm(
            &format!("Move folder {reference} and everything in it to the trash?"),
            a.yes,
        )? {
            declined();
            return Ok(());
        }
        session.apply(Change::DeleteGroup(names), now())?;
    } else {
        let id = entry_id(&session, &reference)?;
        if a.permanent {
            if !confirm(&format!("Delete {reference} permanently?"), a.yes)? {
                declined();
                return Ok(());
            }
            session.apply(Change::Purge(vec![id]), now())?;
        } else {
            session.apply(Change::Recycle(vec![id]), now())?;
        }
    }
    session.save()?;
    eprintln!("Removed {reference}");
    Ok(())
}

pub fn mv(ctx: &Ctx, a: &Mv) -> Result<()> {
    let mut session = ctx.session()?;
    let dest = paths::split(&a.dest);
    if dest.is_empty() {
        usage!("say where to move it");
    }
    let into = a.dest.ends_with('/') || is_folder(&session, &dest);
    let folder_source = !a.source.starts_with("id:")
        && session.resolve(&a.source) == Resolve::Missing
        && is_folder(&session, &paths::split(&a.source));
    if folder_source {
        let from = paths::split(&a.source);
        let to = match (into, from.last()) {
            (true, Some(last)) => [dest, vec![last.clone()]].concat(),
            _ => dest,
        };
        session.apply(Change::RenameGroup { from, to }, now())?;
    } else {
        let id = entry_id(&session, &a.source)?;
        let Some(detail) = session.detail(id) else {
            bail!("no such entry");
        };
        let (group, title) = match (into, dest.split_last()) {
            (true, _) => (dest, detail.summary.title.clone()),
            (false, Some((title, group))) => (group.to_vec(), title.clone()),
            (false, None) => usage!("say where to move it"),
        };
        if title != detail.summary.title {
            let Some(mut draft) = session.draft(id) else {
                bail!("no such entry");
            };
            draft.title = title;
            session.apply(Change::Update { id, draft }, now())?;
        }
        if group != detail.summary.group {
            session.apply(
                Change::Move {
                    ids: vec![id],
                    to: group,
                },
                now(),
            )?;
        }
    }
    session.save()?;
    eprintln!("Moved {} to {}", a.source, a.dest);
    Ok(())
}

pub fn mkdir(ctx: &Ctx, a: &Mkdir) -> Result<()> {
    let names = paths::split(&a.path);
    if names.is_empty() {
        usage!("a folder needs a name");
    }
    let mut session = ctx.session()?;
    session.apply(Change::CreateGroup(names), now())?;
    session.save()?;
    eprintln!("Created {}", a.path);
    Ok(())
}
