mod attachments;
mod autotype;
mod browser;
mod edit;
mod export;
mod generate;
mod get;
mod health;
mod history;
mod import;
mod init;
mod keyfile;
mod kinds;
mod ls;
mod merge;
mod passwd;
mod show;
mod ssh;
mod totp;
mod unlock;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, CommandFactory, Parser, Subcommand};
use rot_core::schema::Schema;
use rot_core::usage;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;
use rot_vault::paths;
use rot_vault::view::EntrySummary;
use rot_vault::{Resolve, Session, Uuid};
use serde::Serialize;

use crate::config::{self, Config};

const GLOBAL_FLAGS: [&str; 5] = [
    "--vault",
    "--key-file",
    "--password-fd",
    "--no-password",
    "--json",
];

#[derive(Parser)]
#[command(
    name = "rot-secrets",
    version,
    about = "Rot Secrets command line: read and edit a KeePass vault",
    long_about = "Read and edit a KeePass (KDBX) vault from the terminal.\n\nWith no command, rot-secrets opens its window. The vault comes from --vault or the vault.path setting. The password is asked for on the terminal without echo, or read from --password-fd."
)]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone)]
pub struct Global {
    #[arg(long, global = true, value_name = "PATH")]
    vault: Option<PathBuf>,
    #[arg(long, global = true, value_name = "FILE")]
    key_file: Option<PathBuf>,
    #[arg(long, global = true, value_name = "FD")]
    password_fd: Option<u32>,
    #[arg(long, global = true)]
    no_password: bool,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Command {
    /// List entry paths
    Ls(ls::Ls),
    /// Search entries
    Find(ls::Find),
    /// Show an entry
    Show(show::Show),
    /// Print or copy one field of an entry
    Get(get::Get),
    /// List and export an entry's attachments
    Attachments(attachments::Attachments),
    /// List and show an entry's earlier versions
    History(history::History),
    /// Type an entry into the focused window with auto-type
    Type(autotype::Type),
    /// Print or copy the current one-time password
    Totp(totp::Totp),
    /// Generate a password
    Generate(generate::Generate),
    /// Add an entry
    Add(edit::Add),
    /// Change an entry
    Edit(edit::Edit),
    /// Move an entry or folder to the trash
    Rm(edit::Rm),
    /// Move or rename an entry or folder
    Mv(edit::Mv),
    /// Create a folder
    Mkdir(edit::Mkdir),
    /// Load, remove and list keys for the SSH agent
    Ssh(ssh::Ssh),
    /// List and disconnect browsers connected for autofill
    Browser(browser::Browser),
    /// List the entry kinds and their fields
    Kinds(kinds::Kinds),
    /// Report weak, reused, old, expired and breached passwords
    Health(health::Health),
    /// Create a new vault
    Init(init::Init),
    /// Change the vault password
    Passwd(passwd::Passwd),
    /// Create a key file
    KeyFile(keyfile::KeyFile),
    /// Import entries from another password manager or browser
    Import(import::Import),
    /// Write the vault unencrypted as KeePass XML, CSV or Bitwarden JSON
    Export(export::Export),
    /// Merge another KeePass vault file into this one
    Merge(merge::Merge),
    /// List or merge sync conflict copies of the vault
    Conflicts(merge::Conflicts),
}

#[derive(Args, Clone)]
pub struct Target {
    #[arg(required_unless_present = "id")]
    path: Option<String>,
    #[arg(long, value_name = "ID", conflicts_with = "path")]
    id: Option<String>,
}

impl Target {
    fn reference(&self) -> String {
        match (&self.id, &self.path) {
            (Some(id), _) => format!("id:{id}"),
            (None, Some(path)) => path.clone(),
            (None, None) => String::new(),
        }
    }
}

pub struct Ctx {
    global: Global,
    config: Config,
}

impl Ctx {
    fn new(global: Global) -> Result<Ctx> {
        let schema = Schema::parse(config::SCHEMA).map_err(anyhow::Error::from)?;
        let loaded = rot_core::config::load_component::<Config>(&schema, config::MIGRATIONS);
        for problem in &loaded.problems {
            eprintln!("rot-secrets: configuration: {problem}");
        }
        Ok(Ctx {
            global,
            config: loaded.value,
        })
    }

    fn json(&self) -> bool {
        self.global.json
    }
}

pub fn is_cli(first: Option<&OsStr>) -> bool {
    let Some(first) = first.and_then(OsStr::to_str) else {
        return false;
    };
    let flag = first.split('=').next().unwrap_or(first);
    let mut command = Cli::command();
    command.build();
    GLOBAL_FLAGS.contains(&flag)
        || command.get_subcommands().any(|c| c.get_name() == first)
}

pub fn run(args: Vec<OsString>) -> ExitCode {
    let cli = Cli::parse_from(std::iter::once(OsString::from("rot-secrets")).chain(args));
    rot_core::cli::finish("rot-secrets", dispatch(cli))
}

fn dispatch(cli: Cli) -> Result<()> {
    let ctx = Ctx::new(cli.global)?;
    match cli.command {
        Command::Ls(a) => ls::ls(&ctx, &a),
        Command::Find(a) => ls::find(&ctx, &a),
        Command::Show(a) => show::run(&ctx, &a),
        Command::Get(a) => get::run(&ctx, &a),
        Command::Attachments(a) => attachments::run(&ctx, &a),
        Command::History(a) => history::run(&ctx, &a),
        Command::Type(a) => autotype::run(&ctx, &a),
        Command::Totp(a) => totp::run(&ctx, &a),
        Command::Generate(a) => generate::run(&ctx, &a),
        Command::Add(a) => edit::add(&ctx, a),
        Command::Edit(a) => edit::edit(&ctx, a),
        Command::Rm(a) => edit::rm(&ctx, &a),
        Command::Mv(a) => edit::mv(&ctx, &a),
        Command::Mkdir(a) => edit::mkdir(&ctx, &a),
        Command::Ssh(a) => ssh::run(&ctx, &a),
        Command::Browser(a) => browser::run(&ctx, &a),
        Command::Kinds(a) => kinds::run(&ctx, &a),
        Command::Health(a) => health::run(&ctx, &a),
        Command::Init(a) => init::run(&ctx, &a),
        Command::Passwd(a) => passwd::run(&ctx, &a),
        Command::KeyFile(a) => keyfile::run(&a),
        Command::Import(a) => import::run(&ctx, &a),
        Command::Export(a) => export::run(&ctx, &a),
        Command::Merge(a) => merge::run(&ctx, &a),
        Command::Conflicts(a) => merge::list(&ctx, &a),
    }
}

#[derive(Serialize)]
struct Row {
    id: String,
    path: String,
    title: String,
    username: String,
    urls: Vec<String>,
    tags: Vec<String>,
    favourite: bool,
    totp: bool,
    modified: i64,
    expires: Option<i64>,
}

impl From<&EntrySummary> for Row {
    fn from(s: &EntrySummary) -> Row {
        Row {
            id: paths::id_hex(s.id),
            path: s.path.clone(),
            title: s.title.clone(),
            username: s.username.clone(),
            urls: s.urls.clone(),
            tags: s.tags.clone(),
            favourite: s.favourite,
            totp: s.has_totp,
            modified: s.modified,
            expires: s.expires,
        }
    }
}

fn entry_id(session: &Session, reference: &str) -> Result<Uuid> {
    find_entry(session, reference, false)
}

fn entry_id_any(session: &Session, reference: &str) -> Result<Uuid> {
    find_entry(session, reference, true)
}

fn find_entry(session: &Session, reference: &str, with_trash: bool) -> Result<Uuid> {
    if let Some(hex) = reference.strip_prefix("id:") {
        let Some(id) = paths::parse_id(hex) else {
            usage!("{hex:?} is not an entry id");
        };
        if session.detail(id).is_none() {
            bail!("no entry has the id {hex}");
        }
        return Ok(id);
    }
    match session.resolve(reference, with_trash) {
        Resolve::Found(id) => Ok(id),
        Resolve::Missing => bail!("no entry named {reference}"),
        Resolve::Ambiguous(found) => {
            let mut message = format!("{reference} matches several entries; pick one with --id:");
            for (id, label) in found {
                message.push_str(&format!("\n  {}  {label}", paths::id_hex(id)));
            }
            bail!(message)
        }
    }
}

fn copy_secret(text: &str) -> Result<()> {
    let done = Cmd::tool("wl-copy")?
        .args(["--paste-once", "--type", "text/plain"])
        .stdin_secret(Secret::new(text.to_string()))
        .capture(&CancelToken::new())
        .context("copying to the clipboard")?;
    if !done.success() {
        return Err(anyhow!(done.describe_failure("wl-copy")));
    }
    eprintln!("Copied to the clipboard; it can be pasted once.");
    Ok(())
}

fn save(session: &mut Session) -> Result<()> {
    let report = session.save()?;
    if let Some(up) = report.upgrade {
        eprintln!(
            "Upgraded the vault from KDBX {}.{} to {}.{}; the original is kept as {}",
            up.from.0,
            up.from.1,
            up.to.0,
            up.to.1,
            up.backup.display()
        );
    }
    Ok(())
}
