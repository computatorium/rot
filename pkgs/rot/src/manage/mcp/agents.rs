//! `rot agents`: per-user setup from /etc/rot/agents/setup.json, merging only
//! what it can merge cleanly.

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::Subcommand;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::common::fsutil;
use crate::common::process::Cmd;
use crate::common::tools;

use super::super::Ctx;
use super::super::util::{note, usage, warn};

const SETUP_JSON: &str = "/etc/rot/agents/setup.json";

#[derive(Debug, Subcommand)]
pub enum AgentsCommand {
    /// Show the installed AI harnesses and editors and what `setup` does for each
    List,

    /// Configure your account for them: Rot's MCP server, the rot skill, nixd
    #[command(
        after_help = "Without ids, every program of /etc/rot/agents/setup.json. Run it as your \
                      own user after the ai-tools or editors group was turned on, and again \
                      after changing their programs; steps already done are skipped."
    )]
    Setup {
        #[arg(value_name = "ID")]
        ids: Vec<String>,

        /// Show what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Deserialize)]
struct Program {
    name: String,
    group: String,
    #[serde(default)]
    system: Vec<String>,
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    Json {
        file: String,
        path: Vec<String>,
        value: Value,
    },
    Link {
        path: String,
        target: String,
    },
    Append {
        file: String,
        marker: String,
        text: String,
    },
    Run {
        argv: Vec<String>,
        #[serde(default)]
        optional: bool,
    },
}

/// Where a step stands for this user.
enum State {
    Done,
    Pending,
    /// It cannot be done automatically; the text says what to do by hand.
    Blocked(String),
    /// A command: whether it is needed cannot be known without running it.
    Command,
}

pub fn run(ctx: &Ctx, command: AgentsCommand) -> Result<()> {
    let programs = load()?;
    match command {
        AgentsCommand::List => list(&programs),
        AgentsCommand::Setup { ids, dry_run } => setup(ctx, &programs, &ids, dry_run),
    }
}

fn load() -> Result<BTreeMap<String, Program>> {
    let text = fsutil::read_opt(Path::new(SETUP_JSON))?.ok_or_else(|| {
        anyhow!(
            "{SETUP_JSON} does not exist: this system was built before `rot agents` existed\n\
             hint: run `rot update`, then try again"
        )
    })?;
    serde_json::from_str(&text).with_context(|| format!("parsing {SETUP_JSON}"))
}

fn list(programs: &BTreeMap<String, Program>) -> Result<()> {
    if programs.is_empty() {
        println!(
            "No AI harnesses or editors are installed by Rot. Turn them on with `rot group \
             enable ai-tools` or `rot group enable editors`."
        );
        return Ok(());
    }
    for (id, p) in programs {
        println!("{id}  {} ({} group)", p.name, p.group);
        for f in &p.system {
            println!("    system-wide  {f}");
        }
        for step in &p.steps {
            let state = match state(step) {
                Ok(State::Done) => "done   ".to_string(),
                Ok(State::Pending) => "to do  ".to_string(),
                Ok(State::Command) => "command".to_string(),
                Ok(State::Blocked(_)) | Err(_) => "by hand".to_string(),
            };
            println!("    {state}      {}", describe(step));
        }
        if p.system.is_empty() && p.steps.is_empty() {
            println!(
                "    no Rot configuration; /run/current-system/sw/share/doc/rot/agents.md shows how to add the MCP server"
            );
        }
    }
    Ok(())
}

fn setup(
    ctx: &Ctx,
    programs: &BTreeMap<String, Program>,
    ids: &[String],
    dry_run: bool,
) -> Result<()> {
    if tools::is_root() && std::env::var_os("SUDO_USER").is_some() {
        bail!("`rot agents setup` configures your own account; run it without sudo");
    }
    for id in ids {
        if !programs.contains_key(id) {
            return Err(usage(format!(
                "`{id}` is not installed by Rot; installed: {}",
                if programs.is_empty() {
                    "none".to_string()
                } else {
                    programs.keys().cloned().collect::<Vec<_>>().join(", ")
                }
            )));
        }
    }
    let mut failed = 0;
    for (id, p) in programs {
        if !ids.is_empty() && !ids.contains(id) {
            continue;
        }
        if p.steps.is_empty() {
            continue;
        }
        println!("{id} ({}):", p.name);
        for step in &p.steps {
            ctx.check_cancel()?;
            let result = state(step).and_then(|s| match s {
                State::Done => {
                    println!("  already done: {}", describe(step));
                    Ok(())
                }
                State::Blocked(why) => {
                    warn(format_args!("{id}: {why}"));
                    failed += 1;
                    Ok(())
                }
                State::Pending | State::Command if dry_run => {
                    println!("  would {}", describe(step));
                    Ok(())
                }
                State::Pending | State::Command => perform(ctx, step).map(|done| {
                    if done {
                        println!("  {}", describe(step));
                    }
                }),
            });
            if let Err(e) = result {
                warn(format_args!("{id}: {}: {e:#}", describe(step)));
                failed += 1;
            }
        }
    }
    if dry_run {
        note("dry run: nothing was changed");
    }
    if failed > 0 {
        bail!("{failed} step(s) need attention; see the messages above");
    }
    Ok(())
}

/// Expand `~/` and `@config/`.
fn expand(path: &str) -> Result<PathBuf> {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("HOME is not set"))?;
        return Ok(PathBuf::from(home).join(rest));
    }
    if let Some(rest) = path.strip_prefix("@config/") {
        return Ok(fsutil::xdg_config_home()?.join(rest));
    }
    if path.starts_with('/') {
        return Ok(PathBuf::from(path));
    }
    bail!("unsupported path {path:?} in {SETUP_JSON}")
}

fn describe(step: &Step) -> String {
    match step {
        Step::Json { file, path, .. } => format!("set {} in {file}", path.join(".")),
        Step::Link { path, target } => format!("link {path} -> {target}"),
        Step::Append { file, marker, .. } => format!("add a {marker} section to {file}"),
        Step::Run { argv, .. } => format!("run `{}`", argv.join(" ")),
    }
}

fn read_json_object(path: &Path) -> Result<Option<Map<String, Value>>> {
    match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Some(Map::new())),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => Ok(Some(m)),
            Ok(_) => bail!("{} is not a JSON object", path.display()),
            Err(e) => bail!(
                "{} is not plain JSON ({e}); comments and trailing commas cannot be merged \
                 safely",
                path.display()
            ),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn get_path<'a>(map: &'a Map<String, Value>, path: &[String]) -> Option<&'a Value> {
    let (last, parents) = path.split_last()?;
    let mut map = map;
    for k in parents {
        map = map.get(k)?.as_object()?;
    }
    map.get(last)
}

fn snippet(path: &[String], value: &Value) -> String {
    let mut v = value.clone();
    for k in path.iter().rev() {
        let mut m = Map::new();
        m.insert(k.clone(), v);
        v = Value::Object(m);
    }
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn state(step: &Step) -> Result<State> {
    Ok(match step {
        Step::Json { file, path, value } => {
            let p = expand(file)?;
            if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
                return Ok(State::Blocked(format!(
                    "{} is a link (managed by another tool); add this to its source:\n{}",
                    p.display(),
                    snippet(path, value)
                )));
            }
            match read_json_object(&p) {
                Err(e) => State::Blocked(format!(
                    "{e:#}; add this by hand:\n{}",
                    snippet(path, value)
                )),
                Ok(Some(m)) if get_path(&m, path) == Some(value) => State::Done,
                Ok(_) => State::Pending,
            }
        }
        Step::Link { path, target } => {
            let p = expand(path)?;
            match fs::read_link(&p) {
                Ok(t) if t == Path::new(target) => State::Done,
                Ok(t) => State::Blocked(format!(
                    "{} points to {}, not {target}; remove it to let Rot link it",
                    p.display(),
                    t.display()
                )),
                Err(_) if fs::symlink_metadata(&p).is_ok() => State::Blocked(format!(
                    "{} exists; remove it to let Rot link it to {target}",
                    p.display()
                )),
                Err(_) => State::Pending,
            }
        }
        Step::Append { file, marker, .. } => {
            let p = expand(file)?;
            match fs::read_to_string(&p) {
                Ok(text) if text.contains(marker.as_str()) => State::Done,
                Ok(_) if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) => {
                    State::Blocked(format!(
                        "{} is a link (managed by another tool); add the {marker} section to \
                         its source",
                        p.display()
                    ))
                }
                Ok(_) => State::Pending,
                Err(e) if e.kind() == ErrorKind::NotFound => State::Pending,
                Err(e) => return Err(e).with_context(|| format!("reading {}", p.display())),
            }
        }
        Step::Run { .. } => State::Command,
    })
}

/// Perform a pending step. Returns whether it did something.
fn perform(ctx: &Ctx, step: &Step) -> Result<bool> {
    match step {
        Step::Json { file, path, value } => {
            let p = expand(file)?;
            let old = fs::read(&p).ok();
            let mut root = read_json_object(&p)?.unwrap_or_default();
            set_path(&mut root, path, value.clone())?;
            let mut text =
                serde_json::to_string_pretty(&Value::Object(root)).context("rendering JSON")?;
            text.push('\n');
            let mode = fs::metadata(&p).map_or(0o644, |m| m.permissions().mode() & 0o7777);
            if let Some(old) = old {
                let backup = p.with_file_name(format!(
                    "{}.rot.bak",
                    p.file_name().unwrap_or_default().to_string_lossy()
                ));
                fsutil::atomic_write(&backup, &old, mode)
                    .with_context(|| format!("saving {}", backup.display()))?;
            }
            fsutil::atomic_write(&p, text.as_bytes(), mode)?;
            Ok(true)
        }
        Step::Link { path, target } => {
            let p = expand(path)?;
            if let Some(dir) = p.parent() {
                fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            }
            symlink(target, &p).with_context(|| format!("linking {}", p.display()))?;
            Ok(true)
        }
        Step::Append { file, text, .. } => {
            let p = expand(file)?;
            if let Some(dir) = p.parent() {
                fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
            }
            let existing = fs::read_to_string(&p).unwrap_or_default();
            let mut f = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&p)
                .with_context(|| format!("opening {}", p.display()))?;
            let sep = match existing.as_str() {
                "" => "",
                s if s.ends_with("\n\n") => "",
                s if s.ends_with('\n') => "\n",
                _ => "\n\n",
            };
            f.write_all(format!("{sep}{text}").as_bytes())
                .with_context(|| format!("writing {}", p.display()))?;
            Ok(true)
        }
        Step::Run { argv, optional } => {
            let (program, args) = argv
                .split_first()
                .ok_or_else(|| anyhow!("empty command in {SETUP_JSON}"))?;
            let Some(path) = tools::find(program) else {
                if *optional {
                    return Ok(false);
                }
                bail!("{program} is not installed");
            };
            let finished = Cmd::path(path).args(args).capture(&ctx.cancel)?;
            if !finished.success() && !*optional {
                bail!(finished.describe_failure(&format!("`{}`", argv.join(" "))));
            }
            Ok(finished.success())
        }
    }
}

fn set_path(root: &mut Map<String, Value>, path: &[String], value: Value) -> Result<()> {
    let (last, parents) = path
        .split_last()
        .ok_or_else(|| anyhow!("empty JSON path in {SETUP_JSON}"))?;
    let mut map = root;
    for k in parents {
        let entry = map
            .entry(k.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        map = match entry {
            Value::Object(m) => m,
            other => bail!("`{k}` is {other}, not an object; set it by hand"),
        };
    }
    map.insert(last.clone(), value);
    Ok(())
}
