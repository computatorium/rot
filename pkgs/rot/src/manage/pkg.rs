//! `rot pkg`: packages from other distributions (Arch with the AUR, Debian,
//! Fedora, …) in Rot-managed Distrobox containers.
//!
//! The declaration is ordinary configuration: `foreign.packages` in the
//! host flake's rot.json (`{ "foreign": { "packages": { "arch": ["spotify"] } } }`),
//! which modules/base/settings.nix turns into `rot.foreign.packages` and
//! the module system merges with any lists written in Nix. The running
//! system publishes what it declares under `/etc/rot/foreign/`; each user's
//! `rot-foreign-sync` brings that user's containers in line with it.
//!
//! `add`/`remove` edit rot.json under the Rot lock (see settings.rs), build,
//! switch like `rot apply --now` and then run the reconciler in the
//! foreground. A failed or interrupted build restores the previous rot.json.
//! The other subcommands work on the invoking user's containers only and
//! never need root.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::Subcommand;
use serde::Deserialize;
use serde_json::Value;

use crate::common::fsutil;
use crate::common::process::{Cmd, describe_status};
use crate::common::tools;

use super::Ctx;
use super::build::Mode;
use super::settings::{self, After, Document};
use super::util::{
    Cancelled, age, current_system, note, run_attached, state_dir, take_lock, usage, utc_date, warn,
};

/// Directory the group module publishes its data in.
pub const FOREIGN_DIR: &str = "/etc/rot/foreign";
/// Every distribution available on this system (id, name, image, commands).
pub const DISTROS_JSON: &str = "/etc/rot/foreign/distros.json";
/// Where `add`/`remove` keep the lists in rot.json (and the option path
/// under `rot`).
pub const SETTINGS_KEY: [&str; 2] = ["foreign", "packages"];
/// The per-user reconciler installed by the group module.
pub const SYNC_TOOL: &str = "rot-foreign-sync";

pub const ENABLE_HINT: &str = "run `rot group enable foreign-packages --now`";

#[derive(Debug, Subcommand)]
pub enum PkgCommand {
    /// Declare packages and install them now, e.g. `rot pkg add arch:spotify debian:htop`
    Add {
        #[arg(value_name = "DISTRO:NAME", required = true)]
        packages: Vec<String>,

        /// Show what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },

    /// Remove declared packages and uninstall them now
    Remove {
        #[arg(value_name = "DISTRO:NAME", required = true)]
        packages: Vec<String>,

        /// Show what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },

    /// Show the declared packages and the state of your containers
    List,

    /// Search a distribution's repositories (the AUR as well for arch)
    Search {
        #[arg(value_name = "DISTRO")]
        distro: String,
        #[arg(value_name = "TERM")]
        term: String,
    },

    /// Bring your containers in line with the declared packages
    Sync {
        #[arg(value_name = "DISTRO")]
        distro: Option<String>,
    },

    /// Upgrade every package inside your containers
    Upgrade {
        #[arg(value_name = "DISTRO")]
        distro: Option<String>,
    },
}

pub fn run(ctx: &Ctx, command: PkgCommand) -> Result<()> {
    match command {
        PkgCommand::Add { packages, dry_run } => edit(ctx, Op::Add, &packages, dry_run),
        PkgCommand::Remove { packages, dry_run } => edit(ctx, Op::Remove, &packages, dry_run),
        PkgCommand::List => list(),
        PkgCommand::Search { distro, term } => search(ctx, &distro, &term),
        PkgCommand::Sync { distro } => sync(ctx, distro.as_deref()),
        PkgCommand::Upgrade { distro } => upgrade(ctx, distro.as_deref()),
    }
}

// ---------------------------------------------------------------------------
// Data published by the group module
// ---------------------------------------------------------------------------

/// One entry of `/etc/rot/foreign/distros.json`.
#[derive(Clone, Debug)]
pub struct Distro {
    pub id: String,
    pub name: String,
    /// Argument vectors by command name (`search`, `upgrade`, …).
    commands: BTreeMap<String, Vec<String>>,
}

impl Distro {
    /// The argument vector of one of the distribution's commands, with the
    /// element `{pkgs}` replaced by `items`, or `items` appended when the
    /// command has no such element.
    pub fn command(&self, which: &str, items: &[&str]) -> Result<Vec<String>> {
        let argv = self
            .commands
            .get(which)
            .filter(|a| !a.is_empty())
            .ok_or_else(|| anyhow!("{DISTROS_JSON} has no `{which}` command for {}", self.id))?;
        let mut out = Vec::with_capacity(argv.len() + items.len());
        let mut placed = false;
        for arg in argv {
            if arg == "{pkgs}" {
                out.extend(items.iter().map(|s| (*s).to_string()));
                placed = true;
            } else {
                out.push(arg.clone());
            }
        }
        if !placed {
            out.extend(items.iter().map(|s| (*s).to_string()));
        }
        Ok(out)
    }
}

/// Container name for a distribution (fixed by the interface).
pub fn container_name(id: &str) -> String {
    format!("rot-{id}")
}

/// Whether an `image` field names an image for this system: a string, or an
/// object keyed by Nix system whose entry for this system is a string.
fn image_available(image: Option<&Value>) -> bool {
    match image {
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Object(by_system)) => by_system
            .get(&current_system())
            .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())),
        Some(Value::Null) => false,
        // Unknown shapes: the module only publishes available distributions.
        _ => true,
    }
}

fn parse_distro(key: Option<&str>, v: &Value) -> Result<Option<Distro>> {
    let obj = v
        .as_object()
        .ok_or_else(|| anyhow!("{DISTROS_JSON}: every distribution must be a JSON object"))?;
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .or(key)
        .ok_or_else(|| anyhow!("{DISTROS_JSON}: a distribution has no `id`"))?
        .to_string();
    if !valid_distro_id(&id) {
        bail!("{DISTROS_JSON}: invalid distribution id {id:?}");
    }
    if !image_available(obj.get("image")) {
        return Ok(None);
    }
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(id.as_str())
        .to_string();
    let mut commands = BTreeMap::new();
    if let Some(Value::Object(cmds)) = obj.get("commands") {
        for (k, v) in cmds {
            if let Some(argv) = v.as_array().and_then(|a| {
                a.iter()
                    .map(|x| x.as_str().map(str::to_string))
                    .collect::<Option<Vec<String>>>()
            }) {
                commands.insert(k.clone(), argv);
            }
        }
    }
    Ok(Some(Distro { id, name, commands }))
}

/// The distributions available here; `None` when the group is disabled.
/// Accepts an object keyed by id or an array of objects with an `id`.
pub fn load_distros() -> Result<Option<Vec<Distro>>> {
    let path = Path::new(DISTROS_JSON);
    let Some(text) = fsutil::read_opt(path)? else {
        return Ok(None);
    };
    let v: Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let mut out = Vec::new();
    match &v {
        Value::Object(map) => {
            for (k, d) in map {
                out.extend(parse_distro(Some(k), d)?);
            }
        }
        Value::Array(items) => {
            for d in items {
                out.extend(parse_distro(None, d)?);
            }
        }
        _ => bail!("{}: expected a JSON object or array", path.display()),
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Some(out))
}

fn require_distros() -> Result<Vec<Distro>> {
    load_distros()?.ok_or_else(|| {
        anyhow!(
            "packages from other distributions are not enabled on this system \
             ({DISTROS_JSON} does not exist)\nhint: {ENABLE_HINT}, then try again"
        )
    })
}

fn find_distro<'a>(distros: &'a [Distro], id: &str) -> Result<&'a Distro> {
    distros
        .iter()
        .find(|d| d.id == id)
        .ok_or_else(|| usage(unknown_distro(distros, id)))
}

fn unknown_distro(distros: &[Distro], id: &str) -> String {
    let ids: Vec<&str> = distros.iter().map(|d| d.id.as_str()).collect();
    if ids.is_empty() {
        format!("unknown distribution `{id}`; none is available on this system")
    } else {
        format!(
            "unknown distribution `{id}`; available on this system: {}",
            ids.join(", ")
        )
    }
}

/// `/etc/rot/foreign/<distro>.json`: what the system declares for one
/// distribution.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Declared {
    pub distro: String,
    pub container: String,
    pub packages: Vec<String>,
    /// Users who get the container; absent means every normal user.
    pub users: Option<Vec<String>>,
}

impl Declared {
    /// Whether `user` gets this distribution's container.
    pub fn applies_to(&self, user: Option<&str>) -> bool {
        match (&self.users, user) {
            (Some(users), Some(u)) => users.iter().any(|x| x == u),
            _ => true,
        }
    }

    fn declares(&self, name: &str) -> bool {
        self.packages.iter().any(|p| p == name)
    }
}

/// Whether the declarations include `distro:name`.
fn declares(declared: &BTreeMap<String, Declared>, distro: &str, name: &str) -> bool {
    declared.get(distro).is_some_and(|d| d.declares(name))
}

/// The declaration for one distribution under `root` (`/etc/rot/foreign`
/// or the same directory inside a built system); `None` when absent.
pub fn read_declared(root: &Path, id: &str) -> Result<Option<Declared>> {
    let path = root.join(format!("{id}.json"));
    let Some(text) = fsutil::read_opt(&path)? else {
        return Ok(None);
    };
    let mut d: Declared =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if d.distro.is_empty() {
        d.distro = id.to_string();
    }
    if d.container.is_empty() {
        d.container = container_name(id);
    }
    Ok(Some(d))
}

/// Every per-distribution declaration under `root`, by id.
pub fn load_declared(root: &Path) -> Result<BTreeMap<String, Declared>> {
    let entries = match fs::read_dir(root) {
        Ok(e) => e,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", root.display())),
    };
    let mut out = BTreeMap::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("listing {}", root.display()))?;
        let file = entry.file_name();
        let Some(id) = file.to_str().and_then(|f| f.strip_suffix(".json")) else {
            continue;
        };
        if id == "distros" || !valid_distro_id(id) {
            continue;
        }
        if let Some(d) = read_declared(root, id)? {
            out.insert(id.to_string(), d);
        }
    }
    Ok(out)
}

/// What exported from a container, per `rot-foreign-sync`'s state file.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Exported {
    pub apps: Vec<String>,
    pub bins: Vec<String>,
}

/// `$XDG_STATE_HOME/rot/foreign/<distro>.json`, written by
/// `rot-foreign-sync`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncState {
    pub managed: Vec<String>,
    pub exported: Exported,
    pub last_sync: Option<i64>,
    pub ok: Option<bool>,
    pub error: Option<String>,
}

pub fn state_path(id: &str) -> Result<PathBuf> {
    Ok(state_dir()?.join("foreign").join(format!("{id}.json")))
}

pub fn load_state(id: &str) -> Result<Option<SyncState>> {
    let path = state_path(id)?;
    let Some(text) = fsutil::read_opt(&path)? else {
        return Ok(None);
    };
    serde_json::from_str(&text)
        .map(Some)
        .with_context(|| format!("parsing {}", path.display()))
}

/// Distributions the current user has state for (packages Rot installed
/// that a sync may still have to remove).
fn ids_with_state() -> Vec<String> {
    let Ok(dir) = state_dir().map(|d| d.join("foreign")) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|f| f.strip_suffix(".json"))
                .filter(|id| valid_distro_id(id))
                .map(str::to_string)
        })
        .collect();
    ids.sort();
    ids
}

/// Name of the invoking user (from the password database).
pub fn current_user() -> Option<String> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call; `buf.len()` is its size.
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            pwd.as_mut_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return std::env::var("USER").ok().filter(|u| !u.is_empty());
    }
    // SAFETY: on success `pwd` is initialised and `pw_name` points into `buf`.
    let name = unsafe { CStr::from_ptr((*result).pw_name) };
    Some(name.to_string_lossy().into_owned())
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

/// Distribution ids are file and container name components.
pub fn valid_distro_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// The same conservative rule as the group module's assertion:
/// `^[A-Za-z0-9@._+-]+$`, not starting with `-`.
pub fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

/// Package names by distribution.
pub type Lists = BTreeMap<String, BTreeSet<String>>;

/// Parse `<distro>:<name>` arguments (syntax only).
fn parse_specs(args: &[String]) -> Result<Lists> {
    let mut out = Lists::new();
    for arg in args {
        let Some((distro, name)) = arg.split_once(':') else {
            return Err(usage(format!(
                "`{arg}`: name the distribution as well, e.g. arch:{arg}"
            )));
        };
        if !valid_distro_id(distro) {
            return Err(usage(format!("`{arg}`: invalid distribution `{distro}`")));
        }
        if !valid_package_name(name) {
            return Err(usage(format!(
                "`{arg}`: invalid package name `{name}` (letters, digits and @ . _ + - only, \
                 not starting with -)"
            )));
        }
        out.entry(distro.to_string())
            .or_default()
            .insert(name.to_string());
    }
    Ok(out)
}

/// The `foreign.packages` lists of rot.json, validated.
pub fn foreign_lists(doc: &Document) -> Result<Lists> {
    let shape =
        || anyhow!("must be a JSON object of package lists, e.g. {{ \"arch\": [\"spotify\"] }}");
    let mut out = Lists::new();
    let Some(v) = doc.get(&SETTINGS_KEY) else {
        return Ok(out);
    };
    let Value::Object(map) = v else {
        return Err(shape());
    };
    for (distro, items) in map {
        if !valid_distro_id(distro) {
            bail!("invalid distribution id {distro:?}");
        }
        let Value::Array(items) = items else {
            return Err(shape());
        };
        let set = out.entry(distro.clone()).or_default();
        for item in items {
            let name = item.as_str().ok_or_else(shape)?;
            if !valid_package_name(name) {
                bail!(
                    "invalid package name {name:?} for {distro} (letters, digits and \
                     @ . _ + - only, not starting with -)"
                );
            }
            set.insert(name.to_string());
        }
    }
    Ok(out)
}

/// Store lists as `foreign.packages`: sorted, unique, empty lists dropped,
/// and no key at all when nothing is left.
fn set_foreign_lists(doc: &mut Document, lists: &Lists) {
    let tidy: serde_json::Map<String, Value> = lists
        .iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(d, names)| {
            (
                d.clone(),
                names.iter().cloned().map(Value::String).collect(),
            )
        })
        .collect();
    if tidy.is_empty() {
        doc.remove(&SETTINGS_KEY);
    } else {
        doc.set(&SETTINGS_KEY, Value::Object(tidy));
    }
}

// ---------------------------------------------------------------------------
// Privilege policy
// ---------------------------------------------------------------------------

fn refuse_sudo() -> Result<()> {
    if tools::is_root() && std::env::var_os("SUDO_USER").is_some() {
        return Err(usage(
            "run `rot pkg` as your user, without sudo; it asks for your password when it needs root",
        ));
    }
    Ok(())
}

/// Containers belong to users; root has none.
fn require_user(what: &str) -> Result<()> {
    refuse_sudo()?;
    if tools::is_root() {
        return Err(usage(format!(
            "`rot pkg {what}` works on your own containers; run it as a normal user"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// add / remove
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Add,
    Remove,
}

fn edit(ctx: &Ctx, op: Op, args: &[String], dry_run: bool) -> Result<()> {
    refuse_sudo()?;
    let requested = parse_specs(args)?;
    let distros = require_distros()?;
    for id in requested.keys() {
        find_distro(&distros, id)?;
    }
    let dir = ctx.flake_dir()?.to_path_buf();
    ctx.host()?;

    let _lock = (!dry_run).then(take_lock).transpose()?;
    let mut doc = Document::load(&dir)?;
    let mut lists = foreign_lists(&doc).map_err(|e| {
        anyhow!(
            "{}: foreign.packages: {e:#}\nhint: fix it with `rot edit rot`; nothing was changed",
            doc.path.display()
        )
    })?;
    let declared = load_declared(Path::new(FOREIGN_DIR))?;

    for (distro, names) in &requested {
        let entry = lists.entry(distro.clone()).or_default();
        for name in names {
            match op {
                Op::Add => {
                    if !entry.insert(name.clone()) {
                        note(format_args!(
                            "{distro}:{name} is already in {}",
                            doc.path.display()
                        ));
                    }
                }
                Op::Remove => {
                    if !entry.remove(name) {
                        if declares(&declared, distro, name) {
                            bail!(
                                "{distro}:{name} is not in {} but declared in your Nix \
                                 configuration (rot.foreign.packages); remove it there with \
                                 `rot edit`; nothing was changed",
                                doc.path.display()
                            );
                        }
                        bail!("{distro}:{name} is not declared; nothing was changed");
                    }
                }
            }
        }
    }

    set_foreign_lists(&mut doc, &lists);
    let changed = doc.changed()?;
    let applied = requested.iter().all(|(d, names)| {
        names
            .iter()
            .all(|n| declares(&declared, d, n) == (op == Op::Add))
    });
    if !changed && applied {
        note("nothing to change: the running system already declares exactly this");
        note("run `rot pkg sync` if your containers are behind");
        return Ok(());
    }

    if dry_run {
        return settings::preview_edit(ctx, &doc, After::Stage(Mode::Switch));
    }
    settings::commit(ctx, &doc, After::Stage(Mode::Switch), |built| {
        check_built(op, &requested, &doc, built)
    })?;

    if tools::is_root() {
        note(
            "containers belong to users: each user's rot-foreign service applies the change in \
             their own session",
        );
        return Ok(());
    }
    sync_after_switch(ctx, &requested)
}

/// Check that a built system declares what was asked for.
fn check_built(op: Op, requested: &Lists, doc: &Document, built: &Path) -> Result<()> {
    let root = built.join("etc/rot/foreign");
    let mut missing = Vec::new();
    for (distro, names) in requested {
        let built_decl = read_declared(&root, distro)?.unwrap_or_default();
        for name in names {
            let present = built_decl.declares(name);
            match op {
                Op::Add if !present => missing.push(format!("{distro}:{name}")),
                Op::Remove if present => warn(format_args!(
                    "{distro}:{name} is still declared in the new system: remove it from \
                     rot.foreign.packages in your .nix files as well"
                )),
                _ => {}
            }
        }
    }
    if !missing.is_empty() {
        let dir = doc.path.parent().unwrap_or(Path::new("/"));
        let git = if dir.join(".git").exists() {
            format!(
                ", and that {} is tracked by Git (`git -C {} add {}`)",
                settings::SETTINGS_FILE,
                dir.display(),
                settings::SETTINGS_FILE
            )
        } else {
            String::new()
        };
        bail!(
            "the new system does not declare {}: the configuration did not read {}\n\
             hint: check that {}/flake.nix passes `hostSource = self;` to rot.lib.mkSystem \
             (or sets rot.settingsFile){git}",
            missing.join(" "),
            doc.path.display(),
            dir.display()
        );
    }
    Ok(())
}

/// Run the reconciler for each touched distribution in the foreground.
fn sync_after_switch(ctx: &Ctx, requested: &Lists) -> Result<()> {
    let user = current_user();
    let mut failed = Vec::new();
    for id in requested.keys() {
        if let Some(d) = read_declared(Path::new(FOREIGN_DIR), id)?
            && !d.applies_to(user.as_deref())
        {
            note(format_args!(
                "{id}: you are not in rot.foreign.users, so nothing is installed for you"
            ));
            continue;
        }
        if let Err(e) = run_sync(ctx, id, false) {
            if e.downcast_ref::<Cancelled>().is_some() {
                return Err(e);
            }
            warn(format_args!("{e:#}"));
            failed.push(id.as_str());
        }
    }
    if !failed.is_empty() {
        bail!(
            "the system was switched, but updating the container(s) {} failed\n\
             hint: run `rot pkg sync {}` to retry; `rot pkg list` shows the last error",
            failed.join(", "),
            failed.first().copied().unwrap_or_default()
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

fn list() -> Result<()> {
    let Some(distros) = load_distros()? else {
        println!("Packages from other distributions are not enabled on this system.");
        println!("  To enable them, {ENABLE_HINT}.");
        return Ok(());
    };
    let declared = load_declared(Path::new(FOREIGN_DIR))?;
    let user = current_user();
    let per_user = !tools::is_root();
    let name_of = |id: &str| -> String {
        distros
            .iter()
            .find(|d| d.id == id)
            .map_or_else(|| id.to_string(), |d| d.name.clone())
    };

    let mut lines = Vec::new();
    if declared.values().all(|d| d.packages.is_empty()) {
        lines.push("No packages from other distributions are declared.".to_string());
        lines.push(format!(
            "  Add one with `rot pkg add <distro>:<name>`; available here: {}",
            distros
                .iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for (id, d) in &declared {
        if d.packages.is_empty() {
            continue;
        }
        lines.push(format!(
            "{id} ({}), container {}",
            name_of(id.as_str()),
            d.container
        ));
        for p in &d.packages {
            lines.push(format!("  {p}"));
        }
        if !per_user {
            continue;
        }
        if !d.applies_to(user.as_deref()) {
            lines.push(format!(
                "  → not set up for you ({} is not in rot.foreign.users)",
                user.as_deref().unwrap_or("this user")
            ));
            continue;
        }
        lines.extend(describe_state(id, Some(d)));
    }
    if per_user {
        for id in ids_with_state() {
            if declared.get(&id).is_some_and(|d| !d.packages.is_empty()) {
                continue;
            }
            if let Ok(Some(s)) = load_state(&id)
                && !s.managed.is_empty()
            {
                lines.push(format!(
                    "{id} ({}), no longer declared",
                    name_of(id.as_str())
                ));
                lines.push(format!(
                    "  → {} package(s) installed by Rot remain: {}; `rot pkg sync {id}` \
                         removes them",
                    s.managed.len(),
                    s.managed.join(", ")
                ));
            }
        }
    }
    println!("{}", lines.join("\n"));
    Ok(())
}

/// Lines describing the current user's container state for a distribution.
fn describe_state(id: &str, declared: Option<&Declared>) -> Vec<String> {
    let state = match load_state(id) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return vec![format!(
                "  → not set up for you yet; `rot pkg sync {id}` does it now"
            )];
        }
        Err(e) => return vec![format!("  → state unreadable: {e:#}")],
    };
    let when = state.last_sync.map_or_else(
        || "never".to_string(),
        |t| format!("{} ({})", utc_date(t), age(t)),
    );
    let mut out = Vec::new();
    if state.ok == Some(false) {
        out.push(format!(
            "  → last sync failed, {when}: {}",
            state.error.as_deref().unwrap_or("no error recorded")
        ));
        out.push(format!(
            "    `rot pkg sync {id}` retries and shows the details"
        ));
    } else {
        out.push(format!(
            "  → last sync {when}: {} app(s) and {} command(s) exported",
            state.exported.apps.len(),
            state.exported.bins.len()
        ));
    }
    if let Some(d) = declared {
        let managed: BTreeSet<&str> = state.managed.iter().map(String::as_str).collect();
        let desired: BTreeSet<&str> = d.packages.iter().map(String::as_str).collect();
        let pending: Vec<&str> = desired.difference(&managed).copied().collect();
        let stale: Vec<&str> = managed.difference(&desired).copied().collect();
        if !pending.is_empty() {
            out.push(format!("    not installed yet: {}", pending.join(", ")));
        }
        if !stale.is_empty() {
            out.push(format!("    still to remove: {}", stale.join(", ")));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// search / sync / upgrade
// ---------------------------------------------------------------------------

/// Run `rot-foreign-sync [--quiet] <distro>` as the invoking user, attached
/// to the terminal.
fn run_sync(ctx: &Ctx, id: &str, quiet: bool) -> Result<()> {
    let tool = tools::find(SYNC_TOOL).ok_or_else(|| {
        anyhow!(
            "`{SYNC_TOOL}` was not found; the foreign-packages group is not active in the running \
             system\nhint: run `rot apply --now`"
        )
    })?;
    let mut cmd = Cmd::path(tool);
    if quiet {
        cmd = cmd.arg("--quiet");
    }
    let cmd = cmd.arg(id);
    run_attached(
        ctx,
        &cmd,
        &format!("updating container {}", container_name(id)),
    )
}

/// `podman container exists`: `Some(true)`/`Some(false)`, `None` when podman
/// could not tell.
pub fn container_exists(ctx: &Ctx, id: &str) -> Result<Option<bool>> {
    let podman = tools::find("podman").ok_or_else(|| {
        anyhow!("podman is not installed; the foreign-packages group is not active\nhint: run `rot apply --now`")
    })?;
    let out = Cmd::path(podman)
        .args(["container", "exists"])
        .arg(container_name(id))
        .capture(&ctx.cancel)?;
    if out.cancelled {
        return Err(Cancelled.into());
    }
    Ok(match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    })
}

/// Create the container through the reconciler when it does not exist.
fn ensure_container(ctx: &Ctx, d: &Distro) -> Result<()> {
    if container_exists(ctx, &d.id)? != Some(false) {
        return Ok(());
    }
    note(format_args!(
        "creating container {} first (downloads the {} image once)",
        container_name(&d.id),
        d.name
    ));
    // `--create` sets the container up even when nothing is declared for it.
    let tool = tools::find(SYNC_TOOL).ok_or_else(|| {
        anyhow!(
            "`{SYNC_TOOL}` was not found; the foreign-packages group is not active in the running \
             system\nhint: run `rot apply --now`"
        )
    })?;
    let cmd = Cmd::path(tool).arg("--create").arg(&d.id);
    run_attached(
        ctx,
        &cmd,
        &format!("creating container {}", container_name(&d.id)),
    )?;
    if container_exists(ctx, &d.id)? == Some(false) {
        bail!(
            "{SYNC_TOOL} finished but container {} does not exist",
            container_name(&d.id)
        );
    }
    Ok(())
}

fn enter_cmd(id: &str, argv: &[String]) -> Result<Cmd> {
    Ok(Cmd::tool("distrobox")?
        .args(["enter", "--name"])
        .arg(container_name(id))
        .arg("--")
        .args(argv))
}

fn search(ctx: &Ctx, distro: &str, term: &str) -> Result<()> {
    require_user("search")?;
    if term.trim().is_empty() || term.starts_with('-') || term.chars().any(char::is_control) {
        return Err(usage(format!(
            "invalid search term {term:?}: give a word, not an option"
        )));
    }
    let distros = require_distros()?;
    let d = find_distro(&distros, distro)?;
    let argv = d.command("search", &[term])?;
    ensure_container(ctx, d)?;

    let cmd = enter_cmd(&d.id, &argv)?;
    ctx.check_cancel()?;
    let status = cmd.run_attached(&ctx.cancel)?;
    if ctx.cancel.is_cancelled() || status.signal() == Some(libc::SIGINT) {
        ctx.cancel.cancel();
        return Err(Cancelled.into());
    }
    match status.code() {
        Some(0) => Ok(()),
        // Package managers report "no match" with status 1.
        Some(1) => bail!(
            "nothing in {} matched `{term}` (or the search failed; see above)",
            d.name
        ),
        _ => bail!("searching {} failed ({})", d.name, describe_status(status)),
    }
}

/// Distributions to sync or upgrade when none is named: those declared for
/// this user, plus those Rot still has packages installed in.
fn default_targets(distros: &[Distro]) -> Result<Vec<String>> {
    let user = current_user();
    let mut ids: BTreeSet<String> = load_declared(Path::new(FOREIGN_DIR))?
        .into_iter()
        .filter(|(_, d)| !d.packages.is_empty() && d.applies_to(user.as_deref()))
        .map(|(id, _)| id)
        .collect();
    for id in ids_with_state() {
        if load_state(&id)
            .ok()
            .flatten()
            .is_some_and(|s| !s.managed.is_empty())
        {
            ids.insert(id);
        }
    }
    Ok(ids
        .into_iter()
        .filter(|id| distros.iter().any(|d| &d.id == id))
        .collect())
}

fn sync(ctx: &Ctx, distro: Option<&str>) -> Result<()> {
    require_user("sync")?;
    let distros = require_distros()?;
    let ids = match distro {
        Some(id) => vec![find_distro(&distros, id)?.id.clone()],
        None => default_targets(&distros)?,
    };
    if ids.is_empty() {
        note("no packages from other distributions are declared for you; nothing to sync");
        return Ok(());
    }
    let mut failed = Vec::new();
    for id in &ids {
        if let Err(e) = run_sync(ctx, id, false) {
            if e.downcast_ref::<Cancelled>().is_some() {
                return Err(e);
            }
            warn(format_args!("{e:#}"));
            failed.push(id.as_str());
        }
    }
    if !failed.is_empty() {
        bail!(
            "updating {} failed\nhint: the messages above name the problem; `rot doctor` checks \
             the container setup",
            failed.join(", ")
        );
    }
    Ok(())
}

fn upgrade(ctx: &Ctx, distro: Option<&str>) -> Result<()> {
    require_user("upgrade")?;
    let distros = require_distros()?;
    let ids = match distro {
        Some(id) => {
            let d = find_distro(&distros, id)?;
            if container_exists(ctx, &d.id)? == Some(false) {
                bail!(
                    "container {} does not exist yet\nhint: `rot pkg sync {}` creates it",
                    container_name(&d.id),
                    d.id
                );
            }
            vec![d.id.clone()]
        }
        None => {
            let mut ids = Vec::new();
            for id in default_targets(&distros)? {
                if container_exists(ctx, &id)? == Some(false) {
                    note(format_args!(
                        "skipping {id}: container {} does not exist yet (`rot pkg sync {id}` \
                         creates it)",
                        container_name(&id)
                    ));
                } else {
                    ids.push(id);
                }
            }
            ids
        }
    };
    if ids.is_empty() {
        note("no containers to upgrade");
        return Ok(());
    }
    let mut failed = Vec::new();
    for id in &ids {
        let d = find_distro(&distros, id)?;
        let argv = d.command("upgrade", &[])?;
        let result = enter_cmd(id, &argv)
            .and_then(|cmd| run_attached(ctx, &cmd, &format!("upgrading {}", d.name)))
            // New versions may ship other desktop entries or commands.
            // A full (not --quiet) sync: --quiet skips work when the
            // declared list is unchanged, which is the case after an upgrade.
            .and_then(|()| run_sync(ctx, id, false));
        if let Err(e) = result {
            if e.downcast_ref::<Cancelled>().is_some() {
                return Err(e);
            }
            warn(format_args!("{e:#}"));
            failed.push(id.as_str());
        }
    }
    if !failed.is_empty() {
        bail!(
            "upgrading {} failed; see the messages above",
            failed.join(", ")
        );
    }
    Ok(())
}
