//! `rot pkg`: packages from other distributions (Arch with the AUR, Debian,
//! Ubuntu, Fedora, …) in Rot-managed Distrobox containers.
//!
//! The declaration is ordinary configuration: `foreign.packages` and
//! `foreign.repos` in the host flake's rot.json
//! (`{ "foreign": { "packages": { "arch": ["spotify"] } } }`), which
//! modules/base/settings.nix turns into `rot.foreign.packages` and
//! `rot.foreign.repos`; the module system merges them with any written in
//! Nix. The running system publishes what it declares under
//! `/etc/rot/foreign/`; each user's `rot-foreign-sync` brings that user's
//! containers in line with it.
//!
//! `add`/`remove` and `repo add`/`repo remove` edit rot.json under the Rot
//! lock (see settings.rs), build, switch like `rot apply --now` and then run
//! the reconciler in the foreground. A failed or interrupted build restores
//! the previous rot.json. The other subcommands work on the invoking user's
//! containers only and never need root.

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
/// Where `repo add`/`repo remove` keep the repositories in rot.json.
pub const REPOS_KEY: [&str; 2] = ["foreign", "repos"];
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

    /// Show the declared packages and repositories and the state of your containers
    List,

    /// Search a distribution's repositories (the AUR as well for arch)
    Search {
        #[arg(value_name = "DISTRO")]
        distro: String,
        #[arg(value_name = "TERM")]
        term: String,
    },

    /// Bring your containers in line with the declared packages and repositories
    Sync {
        #[arg(value_name = "DISTRO")]
        distro: Option<String>,
    },

    /// Upgrade every package inside your containers (AUR packages included)
    Upgrade {
        #[arg(value_name = "DISTRO")]
        distro: Option<String>,

        /// List the pending upgrades, and change nothing
        #[arg(long)]
        dry_run: bool,
    },

    /// Show an AUR package's build files, or what changed in them since the
    /// version built here, e.g. `rot pkg review arch spotify`
    Review {
        #[arg(value_name = "DISTRO")]
        distro: String,
        #[arg(value_name = "PACKAGE")]
        package: String,
    },

    /// Delete downloaded packages and build files inside your containers
    Clean {
        #[arg(value_name = "DISTRO")]
        distro: Option<String>,

        /// Show what would be cleaned, and delete nothing
        #[arg(long)]
        dry_run: bool,
    },

    /// Third-party repositories: PPAs, COPRs, OBS and other signed repositories
    Repo {
        #[command(subcommand)]
        command: RepoCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum RepoCommand {
    /// Declare a repository and add it now, e.g. `rot pkg repo add ubuntu ppa:deadsnakes/ppa`
    Add {
        #[arg(value_name = "DISTRO")]
        distro: String,

        /// ppa:<owner>/<name>, copr:<owner>/<project>, obs:<project>/<repository>,
        /// or the https address of a signed repository (with --name, --key and
        /// --fingerprint)
        #[arg(value_name = "SOURCE")]
        source: String,

        /// Name of the repository (on Arch Linux its database name)
        #[arg(long)]
        name: Option<String>,

        /// HTTPS address of the repository's signing key
        #[arg(long, value_name = "URL")]
        key: Option<String>,

        /// Full fingerprint of the signing key to trust
        #[arg(long)]
        fingerprint: Option<String>,

        /// Debian and Ubuntu: a suite (repeatable); {codename} is the container's release
        #[arg(long = "suite", value_name = "SUITE")]
        suites: Vec<String>,

        /// Debian and Ubuntu: a component (repeatable; default main)
        #[arg(long = "component", value_name = "COMPONENT")]
        components: Vec<String>,

        /// Show what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },

    /// Remove a declared repository (by name or source) and what Rot added for it
    Remove {
        #[arg(value_name = "DISTRO")]
        distro: String,
        #[arg(value_name = "REPO")]
        repo: String,

        /// Show what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
    },

    /// Check that the declared repositories are reachable and signed by the
    /// trusted keys (uses the network)
    Check {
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
        PkgCommand::Upgrade { distro, dry_run } => upgrade(ctx, distro.as_deref(), dry_run),
        PkgCommand::Review { distro, package } => review(ctx, &distro, &package),
        PkgCommand::Clean { distro, dry_run } => clean(ctx, distro.as_deref(), dry_run),
        PkgCommand::Repo { command } => match command {
            RepoCommand::Add {
                distro,
                source,
                name,
                key,
                fingerprint,
                suites,
                components,
                dry_run,
            } => {
                let entry = repo_entry(&source, name, key, fingerprint, suites, components)?;
                edit_repo(ctx, Op::Add, &distro, RepoArg::Entry(entry), dry_run)
            }
            RepoCommand::Remove {
                distro,
                repo,
                dry_run,
            } => edit_repo(ctx, Op::Remove, &distro, RepoArg::Named(repo), dry_run),
            RepoCommand::Check { distro } => check_repos(ctx, distro.as_deref()),
        },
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
    /// Why the distribution is not offered on this system (no image for
    /// its architecture); `None` when it is.
    pub unavailable: Option<String>,
    /// Argument vectors by command name (`search`, `upgrade`, …).
    commands: BTreeMap<String, Vec<String>>,
    /// Repository kinds it accepts (`url`, `ppa`, `copr`, `obs`).
    pub repo_kinds: Vec<String>,
    /// Format of its repository definitions (`deb822`, `rpm-md`, `pacman`).
    pub repo_format: Option<String>,
}

impl Distro {
    pub fn available(&self) -> bool {
        self.unavailable.is_none()
    }

    pub fn has_command(&self, which: &str) -> bool {
        self.commands.get(which).is_some_and(|a| !a.is_empty())
    }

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

fn parse_distro(key: Option<&str>, v: &Value) -> Result<Distro> {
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
    let unavailable = (!image_available(obj.get("image"))).then(|| {
        obj.get("unavailable")
            .and_then(Value::as_str)
            .unwrap_or("it has no container image for this system")
            .to_string()
    });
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
    let repos = obj.get("repos");
    let repo_kinds = repos
        .and_then(|r| r.get("kinds"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let repo_format = repos
        .and_then(|r| r.get("format"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(Distro {
        id,
        name,
        unavailable,
        commands,
        repo_kinds,
        repo_format,
    })
}

/// Every distribution the system knows, available here or not; `None`
/// when the group is disabled. Accepts an object keyed by id or an array of
/// objects with an `id`.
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
                out.push(parse_distro(Some(k), d)?);
            }
        }
        Value::Array(items) => {
            for d in items {
                out.push(parse_distro(None, d)?);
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

/// An available distribution by id; refuses unknown ones and those not
/// offered on this system, with the reason.
fn find_distro<'a>(distros: &'a [Distro], id: &str) -> Result<&'a Distro> {
    let d = distros
        .iter()
        .find(|d| d.id == id)
        .ok_or_else(|| usage(unknown_distro(distros, id)))?;
    if let Some(why) = &d.unavailable {
        return Err(usage(format!(
            "{} is not available on this system ({}): {why}",
            d.name,
            current_system()
        )));
    }
    Ok(d)
}

fn unknown_distro(distros: &[Distro], id: &str) -> String {
    let ids: Vec<&str> = distros
        .iter()
        .filter(|d| d.available())
        .map(|d| d.id.as_str())
        .collect();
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
    /// Third-party repositories, as normalised by the group module.
    pub repos: Vec<Repo>,
    /// Users who get the container; absent means every normal user.
    pub users: Option<Vec<String>>,
}

/// One declared repository (the group module's normalised form).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Repo {
    pub name: String,
    pub kind: String,
    /// `ppa`, `copr`, `obs`: `<owner>/<name>` and the like.
    pub source: Option<String>,
    /// `url`: the repository's address.
    pub url: Option<String>,
    pub fingerprint: Option<String>,
}

impl Repo {
    /// How the user wrote it: `ppa:owner/name`, or the address.
    pub fn label(&self) -> String {
        match (&self.source, &self.url) {
            (Some(src), _) => format!("{}:{src}", self.kind),
            (None, Some(url)) => url.clone(),
            (None, None) => self.name.clone(),
        }
    }

    fn is(&self, arg: &str) -> bool {
        self.name == arg || self.label() == arg
    }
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

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty() && self.repos.is_empty()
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
    /// Repositories Rot added, by name.
    pub repos: BTreeMap<String, RepoState>,
    pub last_sync: Option<i64>,
    pub ok: Option<bool>,
    pub error: Option<String>,
    /// The reconciler's log of the last run that changed something.
    pub log: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RepoState {
    /// Fingerprint of the signing key Rot trusts for it.
    pub fingerprint: Option<String>,
    pub url: Option<String>,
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
// Repositories in rot.json
// ---------------------------------------------------------------------------

/// Repository entries by distribution, as written in rot.json: a string
/// (`ppa:…`, `copr:…`, `obs:…`) or an object.
pub type RepoLists = BTreeMap<String, Vec<Value>>;

const REPO_FIELDS: [&str; 9] = [
    "name",
    "ppa",
    "copr",
    "obs",
    "url",
    "key",
    "fingerprint",
    "suites",
    "components",
];
const SHORTHANDS: [&str; 3] = ["ppa", "copr", "obs"];

/// What identifies one repository entry.
#[derive(Debug, PartialEq, Eq)]
struct RepoId {
    kind: String,
    /// `<owner>/<name>` and the like, or the address for `url`.
    source: String,
    name: String,
}

impl RepoId {
    fn label(&self) -> String {
        if self.kind == "url" {
            self.source.clone()
        } else {
            format!("{}:{}", self.kind, self.source)
        }
    }

    fn is(&self, arg: &str) -> bool {
        self.name == arg || self.label() == arg
    }
}

fn word(extra: &[u8]) -> impl Fn(u8) -> bool + '_ {
    move |b| b.is_ascii_alphanumeric() || extra.contains(&b)
}

fn all_bytes(s: &str, ok: impl Fn(u8) -> bool) -> bool {
    !s.is_empty() && s.bytes().all(ok)
}

/// The group module's patterns for `ppa`, `copr` and `obs` sources.
fn valid_source(kind: &str, source: &str) -> bool {
    let Some((owner, rest)) = source.split_once('/') else {
        return false;
    };
    match kind {
        "ppa" => [owner, rest].iter().all(|p| {
            p.bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".+-".contains(&b))
        }),
        "copr" => {
            all_bytes(owner.strip_prefix('@').unwrap_or(owner), word(b"_.-"))
                && all_bytes(rest, word(b"_.+-"))
        }
        "obs" => {
            owner.split(':').all(|p| all_bytes(p, word(b"_.+-"))) && all_bytes(rest, word(b"_.+-"))
        }
        _ => false,
    }
}

fn source_example(kind: &str) -> &'static str {
    match kind {
        "ppa" => "ppa:deadsnakes/ppa",
        "copr" => "copr:atim/starship",
        _ => "obs:home:user:project/openSUSE_Tumbleweed",
    }
}

fn valid_repo_name(name: &str) -> bool {
    name.len() <= 64
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && name.bytes().all(word(b"._+-"))
}

/// Spaces dropped and upper case, as the group module stores it.
fn normalise_fingerprint(f: &str) -> String {
    f.replace(' ', "").to_ascii_uppercase()
}

fn valid_fingerprint(f: &str) -> bool {
    matches!(f.len(), 40 | 64) && f.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The name the group module gives a shorthand repository.
fn default_repo_name(kind: &str, source: &str) -> String {
    let (owner, rest) = source.split_once('/').unwrap_or((source, ""));
    match kind {
        "ppa" => format!("ppa-{owner}-{rest}"),
        "copr" => format!("copr-{}-{rest}", owner.replace('@', "group-")),
        _ => format!("obs-{}", source.replace([':', '/'], "-")),
    }
}

/// Check the shape of one entry (the same rules as the group module,
/// except those that depend on the distribution; see [`check_repo_for`]).
fn parse_repo(v: &Value) -> Result<RepoId> {
    let shorthand = |s: &str| -> Result<RepoId> {
        let (kind, source) = s
            .split_once(':')
            .filter(|(k, _)| SHORTHANDS.contains(k))
            .ok_or_else(|| {
                anyhow!(
                    "{s:?}: a repository written as a string starts with ppa:, copr: or obs:; \
                     describe other repositories with url, key, fingerprint and name"
                )
            })?;
        if !valid_source(kind, source) {
            bail!(
                "{s:?}: {kind} repositories are written {}",
                source_example(kind)
            );
        }
        Ok(RepoId {
            kind: kind.to_string(),
            source: source.to_string(),
            name: default_repo_name(kind, source),
        })
    };
    let obj = match v {
        Value::String(s) => return shorthand(s),
        Value::Object(o) => o,
        _ => bail!("every repository is a string such as \"ppa:owner/name\" or an object"),
    };
    if let Some(k) = obj.keys().find(|k| !REPO_FIELDS.contains(&k.as_str())) {
        bail!(
            "unknown field {k:?} in a repository (fields: {})",
            REPO_FIELDS.join(", ")
        );
    }
    let text = |k: &str| -> Result<Option<&str>> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(_) => bail!("{k} must be a string"),
        }
    };
    let words = |k: &str, ok: &dyn Fn(u8) -> bool| -> Result<usize> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(0),
            Some(Value::Array(a)) => {
                for x in a {
                    if !x.as_str().is_some_and(|s| all_bytes(s, ok)) {
                        bail!("{k} must be a list of plain words");
                    }
                }
                Ok(a.len())
            }
            Some(_) => bail!("{k} must be a list of plain words"),
        }
    };
    let kinds: Vec<&str> = SHORTHANDS
        .iter()
        .chain(&["url"])
        .copied()
        .filter(|k| obj.get(*k).is_some_and(|v| !v.is_null()))
        .collect();
    let [kind] = kinds[..] else {
        bail!("a repository sets exactly one of ppa, copr, obs and url");
    };
    let source = text(kind)?.unwrap_or_default();
    let name = text("name")?;
    if let Some(n) = name
        && !valid_repo_name(n)
    {
        bail!(
            "name {n:?}: letters, digits and . _ + - only (64 at most), starting with a letter \
             or digit"
        );
    }
    let fingerprint = text("fingerprint")?.map(normalise_fingerprint);
    if let Some(f) = &fingerprint
        && !valid_fingerprint(f)
    {
        bail!("fingerprint must be the full 40 (or 64) hexadecimal digits of the key");
    }
    let key = text("key")?;
    let extras = words("suites", &word(b"{}._/-"))? + words("components", &word(b"._-"))?;
    if kind != "url" {
        let id = shorthand(&format!("{kind}:{source}"))?;
        if key.is_some() || extras > 0 {
            bail!(
                "{}: key, suites and components are only for url repositories",
                id.label()
            );
        }
        return Ok(RepoId {
            name: name.map_or(id.name, str::to_string),
            ..id
        });
    }
    if !(source.starts_with("https://") || source.starts_with("http://"))
        || source.contains(char::is_whitespace)
    {
        bail!("url {source:?} must be an http(s) address");
    }
    if !key.is_some_and(|k| k.starts_with("https://") && !k.contains(char::is_whitespace)) {
        bail!("{source}: key must be the https address of the repository's signing key");
    }
    if fingerprint.is_none() {
        bail!("{source}: fingerprint (of the signing key) is required for url repositories");
    }
    let name = name.ok_or_else(|| anyhow!("{source}: name is required for url repositories"))?;
    Ok(RepoId {
        kind: kind.to_string(),
        source: source.to_string(),
        name: name.to_string(),
    })
}

/// The rules that depend on the distribution: the kinds it accepts, and
/// suites for apt.
fn check_repo_for(d: &Distro, v: &Value) -> Result<RepoId> {
    let id = parse_repo(v)?;
    if !d.repo_kinds.contains(&id.kind) {
        if d.repo_kinds.is_empty() {
            bail!(
                "{} takes packages from its official repositories only",
                d.name
            );
        }
        let home = match id.kind.as_str() {
            "ppa" => "PPAs are for Ubuntu; ",
            "copr" => "COPRs are for Fedora; ",
            "obs" => "OBS repositories are for openSUSE; ",
            _ => "",
        };
        bail!(
            "{}: {home}{} takes: {}",
            id.label(),
            d.name,
            d.repo_kinds.join(", ")
        );
    }
    let has = |k: &str| v.get(k).is_some_and(|x| !x.is_null());
    if id.kind == "url" {
        if d.repo_format.as_deref() == Some("deb822") {
            if !has("suites") || v["suites"].as_array().is_some_and(Vec::is_empty) {
                bail!(
                    "{}: give the suite, e.g. --suite stable or --suite '{{codename}}'",
                    id.label()
                );
            }
        } else if has("suites") || has("components") {
            bail!(
                "{}: suites and components are only for Debian and Ubuntu repositories",
                id.label()
            );
        }
    }
    Ok(id)
}

/// The `foreign.repos` entries of rot.json, checked for shape.
pub fn foreign_repos(doc: &Document) -> Result<RepoLists> {
    let shape = || {
        anyhow!(
            "must be a JSON object of repository lists, e.g. \
             {{ \"ubuntu\": [\"ppa:deadsnakes/ppa\"] }}"
        )
    };
    let mut out = RepoLists::new();
    let Some(v) = doc.get(&REPOS_KEY) else {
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
        let mut names = BTreeMap::new();
        for item in items {
            let id = parse_repo(item).map_err(|e| anyhow!("{distro}: {e:#}"))?;
            if let Some(other) = names.insert(id.name.clone(), item)
                && other != item
            {
                bail!(
                    "{distro}: two different repositories are named {}; give one another name",
                    id.name
                );
            }
        }
        out.insert(distro.clone(), items.clone());
    }
    Ok(out)
}

/// Store the repositories as `foreign.repos`, without empty lists.
fn set_foreign_repos(doc: &mut Document, lists: &RepoLists) {
    let tidy: serde_json::Map<String, Value> = lists
        .iter()
        .filter(|(_, l)| !l.is_empty())
        .map(|(d, l)| (d.clone(), Value::Array(l.clone())))
        .collect();
    if tidy.is_empty() {
        doc.remove(&REPOS_KEY);
    } else {
        doc.set(&REPOS_KEY, Value::Object(tidy));
    }
}

/// The rot.json entry for `rot pkg repo add`: the shorthand string when
/// nothing else is given, else an object.
fn repo_entry(
    source: &str,
    name: Option<String>,
    key: Option<String>,
    fingerprint: Option<String>,
    suites: Vec<String>,
    components: Vec<String>,
) -> Result<Value> {
    let plain = name.is_none()
        && key.is_none()
        && fingerprint.is_none()
        && suites.is_empty()
        && components.is_empty();
    let mut obj = serde_json::Map::new();
    match source.split_once(':') {
        Some((kind, rest)) if SHORTHANDS.contains(&kind) => {
            if plain {
                return Ok(Value::String(source.to_string()));
            }
            obj.insert(kind.to_string(), rest.into());
        }
        Some(("http" | "https", _)) => {
            obj.insert("url".to_string(), source.into());
        }
        _ => {
            return Err(usage(format!(
                "`{source}`: give ppa:<owner>/<name>, copr:<owner>/<project>, \
                 obs:<project>/<repository> or the https address of a repository"
            )));
        }
    }
    let fields = [
        ("name", name.map(Value::from)),
        ("key", key.map(Value::from)),
        (
            "fingerprint",
            fingerprint.map(|f| normalise_fingerprint(&f).into()),
        ),
        ("suites", (!suites.is_empty()).then(|| suites.into())),
        (
            "components",
            (!components.is_empty()).then(|| components.into()),
        ),
    ];
    for (k, v) in fields {
        if let Some(v) = v {
            obj.insert(k.to_string(), v);
        }
    }
    Ok(Value::Object(obj))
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
    sync_after_switch(ctx, requested.keys())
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
        return Err(not_read(doc, &missing.join(" ")));
    }
    Ok(())
}

/// The built system lacks what rot.json now declares.
fn not_read(doc: &Document, what: &str) -> anyhow::Error {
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
    anyhow!(
        "the new system does not declare {what}: the configuration did not read {}\n\
         hint: check that {}/flake.nix passes `hostSource = self;` to rot.lib.mkSystem \
         (or sets rot.settingsFile){git}",
        doc.path.display(),
        dir.display()
    )
}

/// Run the reconciler for each touched distribution in the foreground.
fn sync_after_switch<'a>(ctx: &Ctx, ids: impl IntoIterator<Item = &'a String>) -> Result<()> {
    let user = current_user();
    let mut failed = Vec::new();
    for id in ids {
        if let Some(d) = read_declared(Path::new(FOREIGN_DIR), id)?
            && !d.applies_to(user.as_deref())
        {
            note(format_args!(
                "{id}: you are not in rot.foreign.users, so nothing is installed for you"
            ));
            continue;
        }
        if let Err(e) = run_sync(ctx, id) {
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
// repo add / repo remove / repo check
// ---------------------------------------------------------------------------

enum RepoArg {
    /// A new entry, as it goes into rot.json.
    Entry(Value),
    /// A declared repository's name or source.
    Named(String),
}

fn edit_repo(ctx: &Ctx, op: Op, distro: &str, arg: RepoArg, dry_run: bool) -> Result<()> {
    refuse_sudo()?;
    let distros = require_distros()?;
    let d = find_distro(&distros, distro)?;
    if let RepoArg::Entry(v) = &arg {
        check_repo_for(d, v).map_err(|e| usage(format!("{e:#}")))?;
    }
    let dir = ctx.flake_dir()?.to_path_buf();
    ctx.host()?;

    let _lock = (!dry_run).then(take_lock).transpose()?;
    let mut doc = Document::load(&dir)?;
    let mut lists = foreign_repos(&doc).map_err(|e| {
        anyhow!(
            "{}: foreign.repos: {e:#}\nhint: fix it with `rot edit rot`; nothing was changed",
            doc.path.display()
        )
    })?;
    let running = read_declared(Path::new(FOREIGN_DIR), &d.id)?.unwrap_or_default();
    let entries = lists.entry(d.id.clone()).or_default();
    let name = match arg {
        RepoArg::Entry(v) => {
            let id = parse_repo(&v)?;
            match entries
                .iter()
                .find(|e| parse_repo(e).is_ok_and(|x| x.name == id.name))
            {
                Some(old) if *old == v => note(format_args!(
                    "{} is already in {}",
                    id.label(),
                    doc.path.display()
                )),
                Some(old) => bail!(
                    "{}: {} already declares a repository named {} ({}); remove it first or \
                     choose another --name",
                    d.id,
                    doc.path.display(),
                    id.name,
                    parse_repo(old).map(|x| x.label()).unwrap_or_default()
                ),
                None if running.repos.iter().any(|r| r.name == id.name) => bail!(
                    "{}: your Nix configuration already declares a repository named {} \
                     (rot.foreign.repos); choose another --name; nothing was changed",
                    d.id,
                    id.name
                ),
                None => entries.push(v),
            }
            id.name
        }
        RepoArg::Named(arg) => {
            let found = entries
                .iter()
                .filter_map(|e| parse_repo(e).ok())
                .find(|x| x.is(&arg))
                .map(|x| x.name);
            let Some(name) = found else {
                if running.repos.iter().any(|r| r.is(&arg)) {
                    bail!(
                        "{}: {arg} is not in {} but declared in your Nix configuration \
                         (rot.foreign.repos); remove it there with `rot edit`; nothing was changed",
                        d.id,
                        doc.path.display()
                    );
                }
                let names: Vec<String> = running.repos.iter().map(|r| r.name.clone()).collect();
                bail!(
                    "{}: no repository {arg} is declared{}; nothing was changed",
                    d.id,
                    if names.is_empty() {
                        String::new()
                    } else {
                        format!(" (declared: {})", names.join(", "))
                    }
                );
            };
            entries.retain(|e| parse_repo(e).map_or(true, |x| x.name != name));
            name
        }
    };

    set_foreign_repos(&mut doc, &lists);
    let declared_now = running.repos.iter().any(|r| r.name == name);
    if !doc.changed()? && declared_now == (op == Op::Add) {
        note("nothing to change: the running system already declares exactly this");
        note(format_args!(
            "run `rot pkg sync {}` if your container is behind",
            d.id
        ));
        return Ok(());
    }
    if dry_run {
        return settings::preview_edit(ctx, &doc, After::Stage(Mode::Switch));
    }
    settings::commit(ctx, &doc, After::Stage(Mode::Switch), |built| {
        let built_decl = read_declared(&built.join("etc/rot/foreign"), &d.id)?.unwrap_or_default();
        let present = built_decl.repos.iter().any(|r| r.name == name);
        match op {
            Op::Add if !present => return Err(not_read(&doc, &format!("repository {name}"))),
            Op::Remove if present => warn(format_args!(
                "repository {name} is still declared in the new system: remove it from \
                 rot.foreign.repos in your .nix files as well"
            )),
            _ => {}
        }
        Ok(())
    })?;

    if tools::is_root() {
        note(
            "containers belong to users: each user's rot-foreign service applies the change in \
             their own session",
        );
        return Ok(());
    }
    if op == Op::Add && running.packages.is_empty() && container_exists(ctx, &d.id)? == Some(false)
    {
        note(format_args!(
            "{name} is added to your container with the first package you declare for {}",
            d.id
        ));
        return Ok(());
    }
    sync_after_switch(ctx, [&d.id])
}

/// `rot pkg repo check`: fetch and verify each declared repository's key and
/// index (the network is only used here and when syncing).
fn check_repos(ctx: &Ctx, distro: Option<&str>) -> Result<()> {
    require_user("repo check")?;
    let distros = require_distros()?;
    let user = current_user();
    let ids: Vec<String> = match distro {
        Some(id) => vec![find_distro(&distros, id)?.id.clone()],
        None => load_declared(Path::new(FOREIGN_DIR))?
            .into_iter()
            .filter(|(id, d)| {
                !d.repos.is_empty()
                    && d.applies_to(user.as_deref())
                    && distros.iter().any(|x| &x.id == id && x.available())
            })
            .map(|(id, _)| id)
            .collect(),
    };
    if ids.is_empty() {
        note("no repositories are declared for you; nothing to check");
        return Ok(());
    }
    let mut failed = Vec::new();
    for id in &ids {
        if container_exists(ctx, id)? == Some(false) {
            note(format_args!(
                "skipping {id}: container {} does not exist yet (`rot pkg sync {id}` creates it)",
                container_name(id)
            ));
            continue;
        }
        let what = format!("checking the repositories of {}", container_name(id));
        if let Err(e) = run_sync_tool(ctx, &["--check-repos"], id, &what) {
            if e.downcast_ref::<Cancelled>().is_some() {
                return Err(e);
            }
            failed.push(id.as_str());
        }
    }
    if !failed.is_empty() {
        bail!(
            "repositories of {} have problems; see above",
            failed.join(", ")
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
    if declared.values().all(Declared::is_empty) {
        lines.push("No packages from other distributions are declared.".to_string());
        lines.push(format!(
            "  Add one with `rot pkg add <distro>:<name>`; available here: {}",
            distros
                .iter()
                .filter(|d| d.available())
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for (id, d) in &declared {
        if d.is_empty() {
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
        for r in &d.repos {
            lines.push(format!("  repository {} ({})", r.label(), r.name));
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
            if declared.get(&id).is_some_and(|d| !d.is_empty()) {
                continue;
            }
            if let Ok(Some(s)) = load_state(&id)
                && !(s.managed.is_empty() && s.repos.is_empty())
            {
                let left: Vec<String> = s
                    .managed
                    .iter()
                    .cloned()
                    .chain(s.repos.keys().map(|r| format!("repository {r}")))
                    .collect();
                lines.push(format!(
                    "{id} ({}), no longer declared",
                    name_of(id.as_str())
                ));
                lines.push(format!(
                    "  → what Rot added remains: {}; `rot pkg sync {id}` removes it",
                    left.join(", ")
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
            "    `rot pkg sync {id}` retries and shows the details{}",
            state
                .log
                .as_deref()
                .map(|l| format!("; the last run's output is in {l}"))
                .unwrap_or_default()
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
        for r in &d.repos {
            match state.repos.get(&r.name) {
                Some(rs) => out.push(format!(
                    "    {} signed by key {}",
                    r.name,
                    rs.fingerprint.as_deref().unwrap_or("?")
                )),
                None => out.push(format!("    {} not added yet", r.name)),
            }
        }
        let stale_repos: Vec<&str> = state
            .repos
            .keys()
            .filter(|n| !d.repos.iter().any(|r| &r.name == *n))
            .map(String::as_str)
            .collect();
        if !stale_repos.is_empty() {
            out.push(format!(
                "    repositories still to remove: {}",
                stale_repos.join(", ")
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// search / sync / upgrade
// ---------------------------------------------------------------------------

/// Run `rot-foreign-sync <flags> <distro>` as the invoking user, attached
/// to the terminal.
fn run_sync_tool(ctx: &Ctx, flags: &[&str], id: &str, what: &str) -> Result<()> {
    let tool = tools::find(SYNC_TOOL).ok_or_else(|| {
        anyhow!(
            "`{SYNC_TOOL}` was not found; the foreign-packages group is not active in the running \
             system\nhint: run `rot apply --now`"
        )
    })?;
    run_attached(ctx, &Cmd::path(tool).args(flags).arg(id), what)
}

fn run_sync(ctx: &Ctx, id: &str) -> Result<()> {
    let what = format!("updating container {}", container_name(id));
    run_sync_tool(ctx, &[], id, &what)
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
    let what = format!("creating container {}", container_name(&d.id));
    run_sync_tool(ctx, &["--create"], &d.id, &what)?;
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
        .filter(|(_, d)| !d.is_empty() && d.applies_to(user.as_deref()))
        .map(|(id, _)| id)
        .collect();
    for id in ids_with_state() {
        if load_state(&id)
            .ok()
            .flatten()
            .is_some_and(|s| !(s.managed.is_empty() && s.repos.is_empty()))
        {
            ids.insert(id);
        }
    }
    Ok(ids
        .into_iter()
        .filter(|id| distros.iter().any(|d| &d.id == id && d.available()))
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
        if let Err(e) = run_sync(ctx, id) {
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

/// The named distribution, or every target with an existing container.
fn existing_targets(ctx: &Ctx, distros: &[Distro], distro: Option<&str>) -> Result<Vec<String>> {
    if let Some(id) = distro {
        let d = find_distro(distros, id)?;
        if container_exists(ctx, &d.id)? == Some(false) {
            bail!(
                "container {} does not exist yet\nhint: `rot pkg sync {}` creates it",
                container_name(&d.id),
                d.id
            );
        }
        return Ok(vec![d.id.clone()]);
    }
    let mut ids = Vec::new();
    for id in default_targets(distros)? {
        if container_exists(ctx, &id)? == Some(false) {
            note(format_args!(
                "skipping {id}: container {} does not exist yet (`rot pkg sync {id}` creates it)",
                container_name(&id)
            ));
        } else {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// `--dry-run` lists what an upgrade would install; otherwise the
/// reconciler upgrades under its lock and then refreshes the exports (new
/// versions may ship other desktop entries or commands).
fn upgrade(ctx: &Ctx, distro: Option<&str>, dry_run: bool) -> Result<()> {
    require_user("upgrade")?;
    let distros = require_distros()?;
    let ids = existing_targets(ctx, &distros, distro)?;
    if ids.is_empty() {
        note("no containers to upgrade");
        return Ok(());
    }
    let mut failed = Vec::new();
    for id in &ids {
        let d = find_distro(&distros, id)?;
        let result = if dry_run {
            d.command("outdated", &[])
                .and_then(|argv| enter_cmd(id, &argv))
                .and_then(|cmd| {
                    run_attached(ctx, &cmd, &format!("listing the upgrades for {}", d.name))
                })
        } else {
            let what = format!("upgrading {}", container_name(id));
            run_sync_tool(ctx, &["--upgrade"], id, &what)
        };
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

// ---------------------------------------------------------------------------
// review / clean
// ---------------------------------------------------------------------------

fn review(ctx: &Ctx, distro: &str, package: &str) -> Result<()> {
    require_user("review")?;
    if !valid_package_name(package) {
        return Err(usage(format!("invalid package name `{package}`")));
    }
    let distros = require_distros()?;
    let d = find_distro(&distros, distro)?;
    if !d.has_command("review") {
        return Err(usage(format!(
            "{} installs signed, prebuilt packages from its repositories, so there are no build \
             files to review; `rot pkg review` is for the AUR (`rot pkg review arch <package>`)",
            d.name
        )));
    }
    let argv = d.command("review", &[package])?;
    ensure_container(ctx, d)?;
    let cmd = enter_cmd(&d.id, &argv)?;
    run_attached(ctx, &cmd, &format!("reviewing {package}"))
}

fn clean(ctx: &Ctx, distro: Option<&str>, dry_run: bool) -> Result<()> {
    require_user("clean")?;
    let distros = require_distros()?;
    match distro {
        Some(id) => clean_in(ctx, &[find_distro(&distros, id)?], dry_run, true),
        None => clean_containers(ctx, dry_run),
    }
}

/// For `rot clean`: delete downloaded packages and build files in the
/// invoking user's existing containers. Never creates a container; does
/// nothing as root or when the group is off.
pub fn clean_containers(ctx: &Ctx, dry_run: bool) -> Result<()> {
    if tools::is_root() || tools::find(SYNC_TOOL).is_none() {
        return Ok(());
    }
    let Some(distros) = load_distros()? else {
        return Ok(());
    };
    let targets: Vec<&Distro> = distros.iter().filter(|d| d.available()).collect();
    clean_in(ctx, &targets, dry_run, false)
}

fn clean_in(ctx: &Ctx, targets: &[&Distro], dry_run: bool, named: bool) -> Result<()> {
    let mut failed = Vec::new();
    for d in targets {
        if container_exists(ctx, &d.id)? != Some(true) {
            if named {
                note(format_args!(
                    "container {} does not exist; nothing to clean",
                    container_name(&d.id)
                ));
            }
            continue;
        }
        if dry_run {
            d.command("clean", &[])?;
            note(format_args!(
                "would delete downloaded packages and build files in {}",
                container_name(&d.id)
            ));
            continue;
        }
        let what = format!("cleaning {}", container_name(&d.id));
        if let Err(e) = run_sync_tool(ctx, &["--clean"], &d.id, &what) {
            if e.downcast_ref::<Cancelled>().is_some() {
                return Err(e);
            }
            warn(format_args!("{e:#}"));
            failed.push(d.id.as_str());
        }
    }
    if !failed.is_empty() {
        bail!(
            "cleaning {} failed; see the messages above",
            failed.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repo_entries() {
        let id = |v: Value| {
            parse_repo(&v)
                .map(|x| (x.label(), x.kind, x.name))
                .map(|(l, k, n)| (k, n, l))
        };
        assert_eq!(
            id(json!("ppa:deadsnakes/ppa")).unwrap(),
            (
                "ppa".into(),
                "ppa-deadsnakes-ppa".into(),
                "ppa:deadsnakes/ppa".into()
            )
        );
        assert_eq!(
            id(json!("copr:@kdesig/kde")).unwrap().1,
            "copr-group-kdesig-kde"
        );
        assert_eq!(
            id(json!("obs:home:user:project/openSUSE_Tumbleweed"))
                .unwrap()
                .1,
            "obs-home-user-project-openSUSE_Tumbleweed"
        );
        assert_eq!(id(json!({"ppa": "a/b", "name": "x"})).unwrap().1, "x");
        for bad in [
            json!("ppa:Upper/ppa"),
            json!("ppa:a/b/c"),
            json!("deb:a/b"),
            json!({"ppa": "a/b", "copr": "c/d"}),
            json!({"ppa": "a/b", "key": "https://k"}),
            json!({"url": "https://r", "key": "https://k", "name": "r"}),
            json!({"url": "https://r", "key": "http://k", "name": "r",
                   "fingerprint": "0123456789ABCDEF0123456789ABCDEF01234567"}),
            json!({"url": "https://r", "key": "https://k", "name": "r", "fingerprint": "ABCD"}),
            json!({"url": "https://r", "bogus": 1}),
        ] {
            assert!(id(bad.clone()).is_err(), "{bad}");
        }
        let v = repo_entry(
            "https://packages.example.org/apt",
            Some("example".into()),
            Some("https://packages.example.org/key.asc".into()),
            Some("0123 4567 89ab cdef 0123 4567 89AB CDEF 0123 4567".into()),
            vec!["stable".into()],
            vec![],
        )
        .unwrap();
        assert_eq!(
            v["fingerprint"],
            json!("0123456789ABCDEF0123456789ABCDEF01234567")
        );
        assert_eq!(id(v).unwrap().1, "example");
        assert_eq!(
            repo_entry("ppa:a/b", None, None, None, vec![], vec![]).unwrap(),
            json!("ppa:a/b")
        );
    }
}
