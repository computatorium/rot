//! rot.json and the commands built on it: `rot set|unset|get`, `rot group`,
//! `rot list` and `rot option`.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::common::fsutil;
use crate::common::process::{Cmd, Elevation};
use crate::common::release::ReleaseInfo;
use crate::common::tools;
// The installer's reader of the catalog projection; the installed system
// carries the same file as /etc/rot/catalog.json.
use crate::install::catalog::{Catalog, Desktop, Group};
use crate::install::config::nix_str;

use super::Ctx;
use super::autoupdate;
use super::build::{self, Mode, Proposed, StageArgs};
use super::packages;
use super::palettes::{Appearance, Palettes};
use super::pkg;
use super::system::{self, SystemState};
use super::update;
use super::util::{
    Cancelled, current_system, note, pad, run_attached, take_lock, usage, user_temp, warn, writable,
};

/// The settings file inside the host flake.
pub const SETTINGS_FILE: &str = "rot.json";
/// The catalog projection installed by modules/base/management.nix.
pub const CATALOG_JSON: &str = "/etc/rot/catalog.json";

const SUDO: Elevation = Elevation::Sudo { interactive: true };

/// Where to fix a broken rot.json by hand.
pub const EDIT_HINT: &str = "fix it with `rot unset <setting>`, `rot group reset <group>` or \
                         `rot edit rot`";

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

/// What happens after rot.json was edited.
#[derive(Clone, Copy, Debug, Default, Args)]
pub struct ApplyArgs {
    #[command(flatten)]
    pub stage: StageArgs,

    /// Only edit rot.json; build several edits at once later with `rot apply`
    #[arg(long, conflicts_with = "now")]
    pub no_apply: bool,
}

/// How far an edit of rot.json goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// Write the file only.
    Edit,
    /// Write, build and stage the result.
    Stage(Mode),
}

impl ApplyArgs {
    pub fn after(self) -> After {
        if self.no_apply {
            After::Edit
        } else {
            After::Stage(self.stage.mode())
        }
    }
}

/// A single-valued setting of `rot set`, `rot unset` and `rot get`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Key {
    /// Desktop profile (rot.desktop)
    Desktop,
    /// Appearance preset (rot.appearance.theme)
    Theme,
    /// Colour palette of the rot theme (rot.appearance.palette)
    Palette,
    /// Accent colour: palette, a named accent or #rrggbb (rot.appearance.accent)
    Accent,
    /// Default dark or light mode for new sessions, login and splash (rot.appearance.mode)
    Mode,
    /// Interface font, an id from `rot theme fonts ui` (rot.appearance.fonts.ui)
    Font,
    /// Monospace font (rot.appearance.fonts.monospace)
    MonoFont,
    /// Serif font (rot.appearance.fonts.serif)
    SerifFont,
    /// Emoji font (rot.appearance.fonts.emoji)
    EmojiFont,
    /// Interface and monospace font size in points (rot.appearance.fonts.size)
    FontSize,
    /// Fallback fonts for other scripts: auto, basic or full (rot.appearance.fonts.coverage)
    FontCoverage,
    /// Boot splash, on or off (rot.boot.splash)
    Splash,
    /// Known machine profile (rot.hardware.machine)
    Machine,
    /// NVIDIA driver: none, open or proprietary (rot.hardware.nvidia)
    Nvidia,
    /// Laptop power management, on or off (rot.hardware.laptop)
    Laptop,
    /// Automatic updates for the next boot, on or off (rot.updates.automatic)
    Updates,
    /// How often automatic updates check: daily or weekly (rot.updates.schedule)
    UpdateSchedule,
}

impl Key {
    pub const ALL: [Key; 17] = [
        Key::Desktop,
        Key::Theme,
        Key::Palette,
        Key::Accent,
        Key::Mode,
        Key::Font,
        Key::MonoFont,
        Key::SerifFont,
        Key::EmojiFont,
        Key::FontSize,
        Key::FontCoverage,
        Key::Splash,
        Key::Machine,
        Key::Nvidia,
        Key::Laptop,
        Key::Updates,
        Key::UpdateSchedule,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Key::Desktop => "desktop",
            Key::Theme => "theme",
            Key::Palette => "palette",
            Key::Accent => "accent",
            Key::Mode => "mode",
            Key::Font => "font",
            Key::MonoFont => "mono-font",
            Key::SerifFont => "serif-font",
            Key::EmojiFont => "emoji-font",
            Key::FontSize => "font-size",
            Key::FontCoverage => "font-coverage",
            Key::Splash => "splash",
            Key::Machine => "machine",
            Key::Nvidia => "nvidia",
            Key::Laptop => "laptop",
            Key::Updates => "updates",
            Key::UpdateSchedule => "update-schedule",
        }
    }

    /// Path in rot.json, which is also the option path under `rot`.
    pub fn path(self) -> &'static [&'static str] {
        match self {
            Key::Desktop => &["desktop"],
            Key::Theme => &["appearance", "theme"],
            Key::Palette => &["appearance", "palette"],
            Key::Accent => &["appearance", "accent"],
            Key::Mode => &["appearance", "mode"],
            Key::Font => &["appearance", "fonts", "ui"],
            Key::MonoFont => &["appearance", "fonts", "monospace"],
            Key::SerifFont => &["appearance", "fonts", "serif"],
            Key::EmojiFont => &["appearance", "fonts", "emoji"],
            Key::FontSize => &["appearance", "fonts", "size"],
            Key::FontCoverage => &["appearance", "fonts", "coverage"],
            Key::Splash => &["boot", "splash"],
            Key::Machine => &["hardware", "machine"],
            Key::Nvidia => &["hardware", "nvidia"],
            Key::Laptop => &["hardware", "laptop"],
            Key::Updates => &["updates", "automatic"],
            Key::UpdateSchedule => &["updates", "schedule"],
        }
    }

    fn dotted(self) -> String {
        self.path().join(".")
    }

    fn is_bool(self) -> bool {
        matches!(self, Key::Splash | Key::Laptop | Key::Updates)
    }

    /// The `rot.appearance.fonts` role of a font key.
    pub fn font_role(self) -> Option<&'static str> {
        match self {
            Key::Font => Some("ui"),
            Key::MonoFont => Some("monospace"),
            Key::SerifFont => Some("serif"),
            Key::EmojiFont => Some("emoji"),
            _ => None,
        }
    }

    /// The option's default, in words.
    fn default_text(self) -> &'static str {
        match self {
            Key::Desktop => "sway",
            Key::Theme => "the desktop's default theme",
            Key::Palette => "rot-minimal",
            Key::Accent => "palette (the palette's own accent)",
            Key::Mode => "dark",
            Key::Font | Key::MonoFont | Key::SerifFont | Key::EmojiFont => {
                "the desktop's own font, else Rot's (`rot theme fonts`)"
            }
            Key::FontSize => "the desktop's native size (11 for GNOME, 10 elsewhere)",
            Key::FontCoverage => "auto (the scripts of the configured languages)",
            Key::Splash => "on",
            Key::Machine => "none",
            Key::Nvidia => "none",
            Key::Laptop => "off, or the machine profile's value",
            Key::Updates => "on",
            Key::UpdateSchedule => "daily",
        }
    }

    /// The effective value recorded in a system's release.json, or for the
    /// palette and accent in its rot/appearance.json (`root`: the
    /// generation's top-level directory).
    fn effective(self, r: &ReleaseInfo, root: Option<&Path>) -> Option<Value> {
        match self {
            Key::Palette | Key::Accent => {
                let a = Appearance::of_generation(root?).ok()?;
                Some(Value::String(if self == Key::Palette {
                    a.palette
                } else {
                    a.accent
                }))
            }
            Key::Font
            | Key::MonoFont
            | Key::SerifFont
            | Key::EmojiFont
            | Key::FontSize
            | Key::FontCoverage => {
                let f = Appearance::of_generation(root?).ok()?.fonts?;
                Some(match self.font_role() {
                    Some(role) => Value::String(f.id(role)?.to_string()),
                    None if self == Key::FontSize => Value::from(f.size),
                    None => Value::String(f.coverage),
                })
            }
            Key::Desktop => Some(Value::String(r.desktop.clone())),
            Key::Theme => Some(Value::String(r.theme.clone())),
            Key::Mode => Some(Value::String(r.mode.clone())),
            Key::Splash => r.splash.map(Value::Bool),
            Key::Machine => r
                .has_settings()
                .then(|| r.machine.clone().map_or(Value::Null, Value::String)),
            Key::Nvidia => r.nvidia.clone().map(Value::String),
            Key::Laptop => r.laptop.map(Value::Bool),
            Key::Updates | Key::UpdateSchedule => {
                let c = autoupdate::Config::of_generation(root?)?;
                Some(if self == Key::Updates {
                    Value::Bool(c.automatic)
                } else {
                    Value::String(c.schedule)
                })
            }
        }
    }

    /// The JSON value for a command-line argument.
    fn parse(self, arg: &str) -> Result<Value> {
        if self.is_bool() {
            return match arg {
                "on" | "true" | "yes" => Ok(Value::Bool(true)),
                "off" | "false" | "no" => Ok(Value::Bool(false)),
                _ => Err(usage(format!(
                    "{} is `on` or `off`, not `{arg}`",
                    self.name()
                ))),
            };
        }
        if self == Key::FontSize {
            return arg.parse::<u64>().map(Value::from).map_err(|_| {
                usage(format!(
                    "font-size is a whole number of points, not `{arg}`"
                ))
            });
        }
        if arg.is_empty() || arg.chars().any(char::is_control) {
            return Err(usage(format!("invalid value {arg:?} for {}", self.name())));
        }
        Ok(Value::String(arg.to_string()))
    }
}

#[derive(Debug, Subcommand)]
pub enum GroupCommand {
    /// Show every application group, its state and where the state comes from
    List,

    /// Turn groups on (an explicit choice in rot.json), then build and prepare the next boot
    Enable {
        #[arg(value_name = "GROUP", required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        apply: ApplyArgs,
    },

    /// Turn groups off (an explicit choice in rot.json), then build and prepare the next boot
    Disable {
        #[arg(value_name = "GROUP", required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        apply: ApplyArgs,
    },

    /// Forget explicit choices so the desktop's defaults apply again
    Reset {
        #[arg(value_name = "GROUP", required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        apply: ApplyArgs,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ListWhat {
    Desktops,
    Themes,
    Machines,
    Packages,
}

pub fn set(ctx: &Ctx, key: Key, value: &str, apply: ApplyArgs) -> Result<()> {
    let value = key.parse(value)?;
    edit_settings(ctx, apply, |t, doc| {
        if let Some(problem) = t.check_key(key, &value, doc) {
            return Err(usage(format!("{}: {problem}", key.name())));
        }
        let old = t.configured_desktop(doc).id.clone();
        doc.set(key.path(), value.clone());
        if key == Key::Desktop {
            t.adjust_for_desktop(doc, &old);
        }
        Ok(())
    })
}

pub fn unset(ctx: &Ctx, key: Key, apply: ApplyArgs) -> Result<()> {
    edit_settings(ctx, apply, |t, doc| {
        let old = t.configured_desktop(doc).id.clone();
        if doc.remove(key.path()).is_none() {
            note(format_args!(
                "{} is not set in rot.json; it already follows its default ({})",
                key.name(),
                key.default_text()
            ));
            return Ok(());
        }
        note(format_args!(
            "{} follows its default again ({})",
            key.name(),
            key.default_text()
        ));
        if key == Key::Desktop {
            t.adjust_for_desktop(doc, &old);
        }
        Ok(())
    })
}

pub fn group(ctx: &Ctx, command: GroupCommand) -> Result<()> {
    let (ids, op, apply) = match command {
        GroupCommand::List => return group_list(ctx),
        GroupCommand::Enable { ids, apply } => (ids, GroupOp::Enable, apply),
        GroupCommand::Disable { ids, apply } => (ids, GroupOp::Disable, apply),
        GroupCommand::Reset { ids, apply } => (ids, GroupOp::Reset, apply),
    };
    edit_settings(ctx, apply, |t, doc| {
        let desktop = t.configured_desktop(doc);
        for id in &ids {
            let g = t.catalog.group(id).ok_or_else(|| {
                usage(format!(
                    "unknown group `{id}`; groups: {}",
                    t.catalog
                        .groups
                        .iter()
                        .map(|g| g.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?;
            let path = ["groups", id.as_str(), "enable"];
            let default_on = t.default_on(g, desktop);
            let word = |on: bool| if on { "on" } else { "off" };
            match op {
                GroupOp::Enable | GroupOp::Disable => {
                    let on = op == GroupOp::Enable;
                    if let Some(reason) = t.applicability(g, desktop) {
                        return Err(usage(format!(
                            "group `{id}` ({}) does not apply here: {reason}",
                            g.name
                        )));
                    }
                    doc.set(&path, Value::Bool(on));
                    if on == default_on {
                        note(format_args!(
                            "{id} is {} by default for {}; the explicit choice keeps it {} \
                             when the desktop changes",
                            word(on),
                            desktop.name,
                            word(on)
                        ));
                    }
                }
                GroupOp::Reset => {
                    if doc.remove(&path).is_none() {
                        note(format_args!(
                            "{id} already follows the default ({} for {})",
                            word(default_on),
                            desktop.name
                        ));
                    } else {
                        note(format_args!(
                            "{id} follows the default again ({} for {})",
                            word(default_on),
                            desktop.name
                        ));
                    }
                }
            }
        }
        Ok(())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupOp {
    Enable,
    Disable,
    Reset,
}

// ---------------------------------------------------------------------------
// The document
// ---------------------------------------------------------------------------

/// rot.json as it is on disk and as edited.
pub struct Document {
    pub path: PathBuf,
    /// The file's bytes when it was read; `None` when it does not exist.
    original: Option<Vec<u8>>,
    root: Map<String, Value>,
}

impl Document {
    /// Read rot.json from the host flake directory. A missing (or empty)
    /// file is an empty document.
    pub fn load(dir: &Path) -> Result<Document> {
        let path = dir.join(SETTINGS_FILE);
        let original = read_bytes_opt(&path)?;
        let root = match &original {
            Some(bytes) => parse_settings(bytes).map_err(|e| {
                anyhow!(
                    "{}: {e:#}\nhint: fix it with `rot edit rot`",
                    path.display()
                )
            })?,
            None => Map::new(),
        };
        Ok(Document {
            path,
            original,
            root,
        })
    }

    pub fn exists(&self) -> bool {
        self.original.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_empty()
    }

    pub fn get(&self, path: &[&str]) -> Option<&Value> {
        let (last, parents) = path.split_last()?;
        let mut map = &self.root;
        for k in parents {
            map = map.get(*k)?.as_object()?;
        }
        map.get(*last)
    }

    /// Set a value, creating (or replacing non-object) parents.
    pub fn set(&mut self, path: &[&str], value: Value) {
        let Some((last, parents)) = path.split_last() else {
            return;
        };
        let mut map = &mut self.root;
        for k in parents {
            let entry = map.entry(*k).or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            let Value::Object(next) = entry else {
                return;
            };
            map = next;
        }
        map.insert((*last).to_string(), value);
    }

    /// Remove a value; parents left empty are removed too.
    pub fn remove(&mut self, path: &[&str]) -> Option<Value> {
        fn go(map: &mut Map<String, Value>, path: &[&str]) -> Option<Value> {
            let (first, rest) = path.split_first()?;
            if rest.is_empty() {
                return map.remove(*first);
            }
            let child = map.get_mut(*first)?.as_object_mut()?;
            let old = go(child, rest);
            if old.is_some() && child.is_empty() {
                map.remove(*first);
            }
            old
        }
        go(&mut self.root, path)
    }

    /// Pretty JSON with sorted keys and a final newline.
    pub fn render(&self) -> Result<String> {
        let mut text = serde_json::to_string_pretty(&self.root).context("rendering rot.json")?;
        text.push('\n');
        Ok(text)
    }

    /// Whether writing the document would change the file.
    pub fn changed(&self) -> Result<bool> {
        Ok(match &self.original {
            None => !self.root.is_empty(),
            Some(bytes) => bytes.as_slice() != self.render()?.as_bytes(),
        })
    }

    /// The explicit `groups.<id>.enable` choices with a boolean value.
    pub fn explicit_groups(&self) -> Vec<(String, bool)> {
        self.root
            .get("groups")
            .and_then(Value::as_object)
            .map(|groups| {
                groups
                    .iter()
                    .filter_map(|(id, g)| {
                        let on = g.as_object()?.get("enable")?.as_bool()?;
                        Some((id.clone(), on))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn parse_settings(bytes: &[u8]) -> Result<Map<String, Value>> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(bytes).context("not valid JSON")? {
        Value::Object(map) => Ok(map),
        _ => bail!("must contain one JSON object, for example {{ \"desktop\": \"sway\" }}"),
    }
}

fn join_ids<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    ids.collect::<Vec<_>>().join(", ")
}

/// A JSON value as shown in tables and messages.
fn show(v: &Value) -> String {
    match v {
        Value::Bool(true) => "on".to_string(),
        Value::Bool(false) => "off".to_string(),
        Value::Null => "none".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// What validation knows about this system
// ---------------------------------------------------------------------------

/// The catalog projection installed on every Rot system.
pub fn load_catalog() -> Result<Catalog> {
    let path = Path::new(CATALOG_JSON);
    let text = fsutil::read_opt(path)?.ok_or_else(|| {
        anyhow!(
            "{CATALOG_JSON} does not exist, so this system was built from a Rot release without \
             rot.json support\nhint: run `rot update` (or `rot apply` if the Rot input is \
             already current), then try again"
        )
    })?;
    let catalog: Catalog =
        serde_json::from_str(&text).with_context(|| format!("parsing {CATALOG_JSON}"))?;
    catalog
        .validate()
        .with_context(|| format!("invalid catalog {CATALOG_JSON}"))?;
    Ok(catalog)
}

/// The generation that is the default for the next boot and what it was
/// built from: the baseline that pending changes are measured against.
pub struct Baseline {
    pub generation: Option<u64>,
    /// Release metadata of the next-boot generation (else the active one).
    pub release: Option<ReleaseInfo>,
    /// Top-level directory of the generation `release` describes.
    pub root: Option<PathBuf>,
    /// rot.json as recorded in its host source: `None` when no source is
    /// recorded, `Some(None)` when the source has no rot.json.
    settings: Option<Option<Vec<u8>>>,
    /// Whether the next-boot generation is the running one.
    pub active: bool,
}

impl Baseline {
    pub fn read(ctx: &Ctx) -> Baseline {
        let state = SystemState::read().ok();
        let target = state.as_ref().and_then(|s| s.target.clone());
        let from_target = target
            .as_deref()
            .and_then(|t| ReleaseInfo::load_from(&t.join("rot/release.json")).ok());
        let root = if from_target.is_some() {
            target.clone()
        } else {
            Some(PathBuf::from("/run/current-system"))
        };
        let release = from_target.or_else(|| ctx.release.clone());
        let settings = target
            .as_deref()
            .and_then(system::host_source)
            .and_then(|src| read_bytes_opt(&src.join(SETTINGS_FILE)).ok());
        Baseline {
            generation: state.as_ref().and_then(|s| s.target_id),
            release,
            root,
            settings,
            active: state
                .as_ref()
                .is_none_or(|s| s.target.is_some() && s.target == s.active),
        }
    }

    /// Whether the next-boot generation was built from exactly this file;
    /// `None` when that generation records no source.
    pub fn built_from(&self, doc: &Document) -> Option<bool> {
        self.settings
            .as_ref()
            .map(|s| s.as_deref() == doc.original.as_deref())
    }

    /// The explicit settings the next-boot generation was built from.
    pub(super) fn built_document(&self) -> Option<Map<String, Value>> {
        match self.settings.as_ref()? {
            Some(bytes) => parse_settings(bytes).ok(),
            None => Some(Map::new()),
        }
    }

    /// Whether a group is enabled in the next-boot generation.
    fn group_on(&self, id: &str) -> Option<bool> {
        let groups = self.release.as_ref()?.groups.as_ref()?;
        Some(groups.iter().any(|g| g == id))
    }
}

/// Everything validation and the listings need.
pub struct Target {
    pub catalog: Catalog,
    /// Nix system of the running system.
    pub system: String,
    /// Rot platform: `pc` or `apple-silicon`.
    pub platform: String,
    pub baseline: Baseline,
    /// /etc/rot/palettes.json; `None` on systems without it.
    pub palettes: Option<Palettes>,
}

/// Why a group is in its state.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Origin {
    Explicit,
    Default,
    /// Not in rot.json, but the built system differs from the default.
    Nix,
    NotApplicable(String),
}

struct GroupStatus<'c> {
    group: &'c Group,
    /// What the configuration asks for.
    on: bool,
    origin: Origin,
    /// Whether the next `rot apply` changes it.
    pending: bool,
}

impl Target {
    pub fn load(ctx: &Ctx) -> Result<Target> {
        let catalog = load_catalog()?;
        let system = current_system();
        let platform = ctx.release.as_ref().map_or_else(
            || {
                if system.starts_with("aarch64") {
                    "apple-silicon".to_string()
                } else {
                    "pc".to_string()
                }
            },
            |r| r.platform.clone(),
        );
        Ok(Target {
            catalog,
            system,
            platform,
            baseline: Baseline::read(ctx),
            palettes: Palettes::load().ok(),
        })
    }

    /// The desktop the configuration asks for: rot.json's, else the built
    /// system's when that did not come from its rot.json (a desktop set in
    /// a .nix file), else Sway.
    pub fn configured_desktop(&self, doc: &Document) -> &Desktop {
        doc.get(Key::Desktop.path())
            .and_then(Value::as_str)
            .and_then(|id| self.catalog.desktop(id))
            .or_else(|| {
                let from_settings = self
                    .baseline
                    .built_document()
                    .is_some_and(|m| m.contains_key("desktop"));
                if from_settings {
                    return None;
                }
                self.baseline
                    .release
                    .as_ref()
                    .and_then(|r| self.catalog.desktop(&r.desktop))
            })
            .or_else(|| self.catalog.desktop("sway"))
            .unwrap_or(&self.catalog.desktops[0])
    }

    /// Why a group cannot be used with `desktop` here, if it cannot.
    fn applicability(&self, g: &Group, desktop: &Desktop) -> Option<String> {
        if !g.supports(&self.system) {
            return Some(format!("it is not available on {}", self.system));
        }
        if g.graphical && !desktop.graphical() {
            return Some(format!(
                "it needs a graphical desktop and {} has none",
                desktop.name
            ));
        }
        None
    }

    fn default_on(&self, g: &Group, desktop: &Desktop) -> bool {
        self.applicability(g, desktop).is_none() && g.defaults.for_preset(desktop.preset)
    }

    fn group_status<'c>(
        &'c self,
        doc: &Document,
        built: Option<&Map<String, Value>>,
        g: &'c Group,
    ) -> GroupStatus<'c> {
        let desktop = self.configured_desktop(doc);
        let explicit = doc
            .get(&["groups", g.id.as_str(), "enable"])
            .and_then(Value::as_bool);
        let default_on = self.default_on(g, desktop);
        let built_on = self.baseline.group_on(&g.id);
        let same_desktop = self
            .baseline
            .release
            .as_ref()
            .is_some_and(|r| r.desktop == desktop.id);
        let built_explicit = built.is_some_and(|m| {
            m.get("groups")
                .and_then(|gs| gs.get(&g.id))
                .and_then(|e| e.get("enable"))
                .is_some()
        });
        let (on, origin) = if let Some(reason) = self.applicability(g, desktop) {
            (false, Origin::NotApplicable(reason))
        } else if let Some(on) = explicit {
            (on, Origin::Explicit)
        } else {
            match built_on {
                Some(b) if same_desktop && b != default_on && !built_explicit => (b, Origin::Nix),
                _ => (default_on, Origin::Default),
            }
        };
        GroupStatus {
            group: g,
            on,
            origin,
            pending: built_on.is_some_and(|b| b != on),
        }
    }

    /// The problem with one setting's value, if any.
    fn check_key(&self, key: Key, v: &Value, doc: &Document) -> Option<String> {
        if key.is_bool() {
            return (!v.is_boolean()).then(|| format!("expected true or false, not {v}"));
        }
        match key {
            Key::Desktop => {
                let available = || {
                    join_ids(
                        self.catalog
                            .desktops
                            .iter()
                            .filter(|d| d.supports(&self.system))
                            .map(|d| d.id.as_str()),
                    )
                };
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a desktop id, not {v}"));
                };
                match self.catalog.desktop(id) {
                    None => Some(format!(
                        "unknown desktop `{id}`; available: {}",
                        available()
                    )),
                    Some(d) if !d.supports(&self.system) => Some(format!(
                        "{} is not available on {}; available: {}",
                        d.name,
                        self.system,
                        available()
                    )),
                    Some(_) => None,
                }
            }
            Key::Theme => {
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a theme id, not {v}"));
                };
                let desktop = self.configured_desktop(doc);
                if self.catalog.theme_applicable(desktop, id) {
                    return None;
                }
                let offered = join_ids(
                    desktop
                        .themes
                        .iter()
                        .map(String::as_str)
                        .filter(|t| self.catalog.theme_applicable(desktop, t)),
                );
                Some(if self.catalog.theme(id).is_none() {
                    format!("unknown theme `{id}`; {} offers: {offered}", desktop.name)
                } else {
                    format!(
                        "{} does not offer `{id}`; it offers: {offered}",
                        desktop.name
                    )
                })
            }
            Key::Palette => {
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a palette id, not {v}"));
                };
                let p = self.palettes.as_ref()?;
                p.palette_problem(id).or_else(|| {
                    let mode = doc.get(Key::Mode.path()).and_then(Value::as_str)?;
                    p.mode_problem(id, mode)
                        .map(|m| format!("{m}; `rot theme set {id}` picks its mode"))
                })
            }
            Key::Accent => {
                let Some(a) = v.as_str() else {
                    return Some(format!("expected an accent, not {v}"));
                };
                self.palettes.as_ref()?.accent_problem(a)
            }
            Key::Mode => match v.as_str() {
                Some("dark" | "light") => None,
                _ => Some(format!("expected dark or light, not {}", show(v))),
            },
            Key::Font | Key::MonoFont | Key::SerifFont | Key::EmojiFont => {
                let role = key.font_role()?;
                let Some(id) = v.as_str() else {
                    return Some(format!("expected a font id, not {v}"));
                };
                self.palettes
                    .as_ref()?
                    .fonts
                    .as_ref()?
                    .font_problem(role, id)
            }
            Key::FontSize => match v.as_u64() {
                Some(n) => self.palettes.as_ref()?.fonts.as_ref()?.size_problem(n),
                None => Some(format!("expected a whole number of points, not {v}")),
            },
            Key::FontCoverage => match v.as_str() {
                Some("auto" | "basic" | "full") => None,
                _ => Some(format!("expected auto, basic or full, not {}", show(v))),
            },
            Key::Machine => {
                let here = || {
                    join_ids(
                        self.catalog
                            .machines
                            .iter()
                            .filter(|m| m.platform == self.platform)
                            .map(|m| m.id.as_str()),
                    )
                };
                match v {
                    Value::Null => None,
                    Value::String(id) => match self.catalog.machine(id) {
                        None => Some(format!(
                            "unknown machine `{id}`; for {}: {}",
                            self.platform,
                            here()
                        )),
                        Some(m) if m.platform != self.platform => Some(format!(
                            "{} is a {} machine profile, this system is {}; for {}: {}",
                            m.name,
                            m.platform,
                            self.platform,
                            self.platform,
                            here()
                        )),
                        Some(_) => None,
                    },
                    other => Some(format!("expected a machine id, not {other}")),
                }
            }
            Key::Nvidia => match v.as_str() {
                Some("none") => None,
                Some("open" | "proprietary") if self.system == "x86_64-linux" => None,
                Some("open" | "proprietary") => Some(format!(
                    "NVIDIA drivers are only supported on x86_64-linux, not {}",
                    self.system
                )),
                _ => Some(format!(
                    "expected none, open or proprietary, not {}",
                    show(v)
                )),
            },
            Key::UpdateSchedule => match v.as_str() {
                Some("daily" | "weekly") => None,
                _ => Some(format!("expected daily or weekly, not {}", show(v))),
            },
            Key::Splash | Key::Laptop | Key::Updates => None,
        }
    }

    /// Every problem of a document, one line each (`key: problem`).
    pub fn problems(&self, doc: &Document) -> Vec<String> {
        let mut out = Vec::new();
        let groups: BTreeSet<&str> = self.catalog.groups.iter().map(|g| g.id.as_str()).collect();
        for (k, v) in &doc.root {
            match (k.as_str(), v) {
                ("desktop", _) | ("$schema", Value::String(_)) => {}
                (
                    "appearance" | "boot" | "hardware" | "updates" | "groups" | "foreign",
                    Value::Object(m),
                ) => {
                    let allowed: &[&str] = match k.as_str() {
                        "appearance" => &["theme", "palette", "accent", "mode", "fonts"],
                        "boot" => &["splash"],
                        "hardware" => &["machine", "nvidia", "laptop"],
                        "updates" => &["automatic", "schedule"],
                        "foreign" => &["packages", "repos"],
                        _ => &[],
                    };
                    for (sub, sv) in m {
                        if k == "groups" {
                            if !groups.contains(sub.as_str()) {
                                out.push(format!(
                                    "groups.{sub}: unknown group (`rot group list` shows them)"
                                ));
                            } else {
                                match sv {
                                    Value::Object(g) => {
                                        for extra in g.keys().filter(|x| *x != "enable") {
                                            out.push(format!(
                                                "groups.{sub}.{extra}: not a Rot setting; only \
                                                 groups.{sub}.enable is"
                                            ));
                                        }
                                    }
                                    _ => out.push(format!("groups.{sub}: must be a JSON object")),
                                }
                            }
                        } else if !allowed.contains(&sub.as_str()) {
                            out.push(format!(
                                "{k}.{sub}: not a Rot setting; {k} holds {}",
                                allowed.join(", ")
                            ));
                        } else if (k.as_str(), sub.as_str()) == ("appearance", "fonts") {
                            let keys = ["ui", "monospace", "serif", "emoji", "size", "coverage"];
                            match sv {
                                Value::Object(f) => {
                                    for extra in f.keys().filter(|x| !keys.contains(&x.as_str())) {
                                        out.push(format!(
                                            "appearance.fonts.{extra}: not a Rot setting; \
                                             appearance.fonts holds {}",
                                            keys.join(", ")
                                        ));
                                    }
                                }
                                _ => {
                                    out.push("appearance.fonts: must be a JSON object".to_string())
                                }
                            }
                        }
                    }
                }
                ("appearance" | "boot" | "hardware" | "updates" | "groups" | "foreign", _) => {
                    out.push(format!("{k}: must be a JSON object"));
                }
                ("packages", _) => {
                    if let Err(e) = packages::listed(doc) {
                        out.push(format!("packages: {e:#}"));
                    }
                }
                _ => out.push(format!(
                    "{k}: not a Rot setting; rot.json holds desktop, appearance, boot, \
                     hardware, updates, groups, foreign and packages"
                )),
            }
        }
        for key in Key::ALL {
            if let Some(v) = doc.get(key.path())
                && let Some(p) = self.check_key(key, v, doc)
            {
                out.push(format!("{}: {p}", key.dotted()));
            }
        }
        let desktop = self.configured_desktop(doc);
        for (id, value) in doc
            .root
            .get("groups")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let Some(g) = self.catalog.group(id) else {
                continue;
            };
            match value.get("enable") {
                None => {}
                Some(Value::Bool(true)) => {
                    if let Some(reason) = self.applicability(g, desktop) {
                        out.push(format!(
                            "groups.{id}.enable: {} does not apply here: {reason}",
                            g.name
                        ));
                    }
                }
                Some(Value::Bool(false)) => {}
                Some(other) => out.push(format!(
                    "groups.{id}.enable: expected true or false, not {other}"
                )),
            }
        }
        match pkg::foreign_lists(doc) {
            Err(e) => out.push(format!("foreign.packages: {e:#}")),
            Ok(lists) if lists.values().any(|l| !l.is_empty()) => {
                if let Some(g) = self.catalog.group("foreign-packages") {
                    let built = self.baseline.built_document();
                    if !self.group_status(doc, built.as_ref(), g).on {
                        out.push(
                            "foreign.packages: lists packages, but the foreign-packages group is \
                             off; `rot group enable foreign-packages` turns it on"
                                .to_string(),
                        );
                    }
                }
            }
            Ok(_) => {}
        }
        if let Err(e) = pkg::foreign_repos(doc) {
            out.push(format!("foreign.repos: {e:#}"));
        }
        out
    }

    /// After the desktop changed: drop explicit choices that no longer
    /// apply and report what changes.
    fn adjust_for_desktop(&self, doc: &mut Document, old: &str) {
        let new = self.configured_desktop(doc).clone();
        if new.id == old {
            return;
        }
        let Some(old) = self.catalog.desktop(old).cloned() else {
            return;
        };
        if let Some(theme) = doc
            .get(Key::Theme.path())
            .and_then(Value::as_str)
            .map(str::to_string)
            && !self.catalog.theme_applicable(&new, &theme)
        {
            doc.remove(Key::Theme.path());
            note(format_args!(
                "dropped theme `{theme}`, which {} does not offer; it uses its default `{}`",
                new.name, new.default_theme
            ));
        }
        let explicit = doc.explicit_groups();
        let mut kept = Vec::new();
        for (id, on) in &explicit {
            let Some(g) = self.catalog.group(id) else {
                continue;
            };
            match self.applicability(g, &new) {
                Some(reason) => {
                    doc.remove(&["groups", id.as_str(), "enable"]);
                    note(format_args!(
                        "dropped your choice `{id}` {}, which does not apply to {}: {reason}; \
                         `rot group {} {id}` restores it on a desktop where it applies",
                        if *on { "on" } else { "off" },
                        new.name,
                        if *on { "enable" } else { "disable" }
                    ));
                }
                None => kept.push(format!("{id} {}", if *on { "on" } else { "off" })),
            }
        }
        if !kept.is_empty() {
            note(format_args!("kept your group choices: {}", kept.join(", ")));
        }
        let mut changes = Vec::new();
        for g in &self.catalog.groups {
            if explicit.iter().any(|(id, _)| id == &g.id) {
                continue;
            }
            let (before, after) = (self.default_on(g, &old), self.default_on(g, &new));
            if before != after {
                changes.push(format!("{}{}", if after { "+" } else { "-" }, g.id));
            }
        }
        if !changes.is_empty() {
            note(format_args!(
                "groups that follow the defaults change with {}: {}",
                new.name,
                changes.join(" ")
            ));
        }
    }
}

/// After `rot edit rot`: warn about problems of the saved file, which the
/// build would otherwise refuse with an assertion.
pub fn report_problems(ctx: &Ctx, dir: &Path) {
    let problems = match Document::load(dir) {
        Err(e) => vec![format!("{e:#}")],
        Ok(doc) => match Target::load(ctx) {
            Ok(t) => t.problems(&doc),
            Err(e) => {
                warn(format_args!("{SETTINGS_FILE} was not checked: {e:#}"));
                return;
            }
        },
    };
    if !problems.is_empty() {
        warn(format_args!(
            "{} has problems that the build will refuse:\n  {}\nhint: run `rot edit rot` again \
             to fix them",
            dir.join(SETTINGS_FILE).display(),
            problems.join("\n  ")
        ));
    }
}

// ---------------------------------------------------------------------------
// Editing: lock, edit, validate, write, build, stage
// ---------------------------------------------------------------------------

/// Take the lock, load rot.json, apply `edit`, validate the result, write
/// it and, unless `--no-apply`, build and stage it.
pub(super) fn edit_settings<F>(ctx: &Ctx, apply: ApplyArgs, edit: F) -> Result<()>
where
    F: FnOnce(&Target, &mut Document) -> Result<()>,
{
    let dir = ctx.flake_dir()?.to_path_buf();
    ctx.host()?;
    let _lock = take_lock()?;
    let target = Target::load(ctx)?;
    let mut doc = Document::load(&dir)?;
    edit(&target, &mut doc)?;

    let problems = target.problems(&doc);
    if !problems.is_empty() {
        bail!(
            "nothing was changed: {} would have problems:\n  {}\nhint: {EDIT_HINT}",
            doc.path.display(),
            problems.join("\n  ")
        );
    }
    let after = apply.after();
    if !doc.changed()? {
        match (after, target.baseline.built_from(&doc)) {
            (After::Edit, _) => {
                note(format_args!(
                    "nothing to change: {} already says this",
                    doc.path.display()
                ));
                return Ok(());
            }
            (After::Stage(Mode::Boot), Some(true)) => {
                note(format_args!(
                    "nothing to change: {} already says this, and generation {} was built from it",
                    doc.path.display(),
                    target
                        .baseline
                        .generation
                        .map_or_else(|| "?".to_string(), |n| n.to_string())
                ));
                return Ok(());
            }
            // Not built yet (or switching now): build and stage what is there.
            _ => {}
        }
    }
    if apply.stage.dry_run {
        return preview_edit(ctx, &doc, after);
    }
    commit(ctx, &doc, after, |built| verify_built(&doc, built))?;
    Ok(())
}

/// `--dry-run` of an edit: the change to rot.json and, unless `--no-apply`,
/// what building and staging it would do. Changes nothing.
pub fn preview_edit(ctx: &Ctx, doc: &Document, after: After) -> Result<()> {
    let new = doc.render()?;
    if doc.changed()? {
        let old = doc
            .original
            .as_deref()
            .map(String::from_utf8_lossy)
            .unwrap_or_default();
        println!("{}", doc.path.display());
        for line in line_diff(&old, &new) {
            println!("{line}");
        }
    } else {
        note(format_args!("{} would not change", doc.path.display()));
    }
    match after {
        After::Stage(mode) => build::preview(ctx, Proposed::Settings(&new), mode),
        After::Edit => {
            note("dry run: nothing was changed");
            Ok(())
        }
    }
}

/// Every line of `new`, marked `+` where it is not in `old`, with the
/// removed lines of `old` marked `-` in place.
fn line_diff(old: &str, new: &str) -> Vec<String> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push(format!("  {}", a[i]));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            out.push(format!("- {}", a[i]));
            i += 1;
        } else {
            out.push(format!("+ {}", b[j]));
            j += 1;
        }
    }
    out
}

/// Check that a built system took its settings from rot.json.
fn verify_built(doc: &Document, built: &Path) -> Result<()> {
    if doc.is_empty() {
        return Ok(());
    }
    let dir = doc.path.parent().unwrap_or(Path::new("/"));
    let hint = format!(
        "check that {}/flake.nix passes `hostSource = self;` to rot.lib.mkSystem (or sets \
         rot.settingsFile), and in a Git repository that {SETTINGS_FILE} is tracked; a value \
         forced with lib.mkForce in a .nix file also overrides rot.json",
        dir.display()
    );
    let release = ReleaseInfo::load_from(&built.join("rot/release.json"))?;
    if !release.has_settings() {
        bail!(
            "the new system was built from a Rot release that does not read {SETTINGS_FILE}\n\
             hint: run `rot update` to move to a current release, then try again"
        );
    }
    let mut wrong = Vec::new();
    for key in Key::ALL {
        if let (Some(want), Some(got)) = (doc.get(key.path()), key.effective(&release, Some(built)))
            && *want != got
        {
            wrong.push(format!(
                "{} is {} (rot.json: {})",
                key.name(),
                show(&got),
                show(want)
            ));
        }
    }
    if doc.get(&[packages::SETTINGS_KEY]).is_some() {
        let seen = system::host_source(built)
            .and_then(|src| read_bytes_opt(&src.join(SETTINGS_FILE)).ok().flatten());
        if seen.as_deref() != Some(doc.render()?.as_bytes()) {
            wrong.push(format!(
                "the build did not read the packages of {SETTINGS_FILE}"
            ));
        }
    }
    let enabled = release.groups.as_deref().unwrap_or_default();
    for (id, on) in doc.explicit_groups() {
        if enabled.contains(&id) != on {
            wrong.push(format!(
                "group {id} is {} (rot.json: {})",
                if on { "off" } else { "on" },
                if on { "on" } else { "off" }
            ));
        }
    }
    if !wrong.is_empty() {
        bail!(
            "the new system does not follow {}: {}\nhint: {hint}",
            doc.path.display(),
            wrong.join("; ")
        );
    }
    Ok(())
}

/// Write the edited document over rot.json and, for [`After::Stage`],
/// build, verify and stage the result. A failed or interrupted build puts
/// the previous file back. Returns the staged closure.
pub fn commit<V>(ctx: &Ctx, doc: &Document, after: After, verify: V) -> Result<Option<PathBuf>>
where
    V: FnOnce(&Path) -> Result<()>,
{
    let dir = doc
        .path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", doc.path.display()))?;
    let changed = doc.changed()?;
    if changed {
        let untracked = dir.join(".git").exists()
            && (doc.original.is_none() || git_tracked(ctx, dir, SETTINGS_FILE) == Some(false));
        write_host_file(ctx, &doc.path, doc.render()?.as_bytes())?;
        note(format_args!("updated {}", doc.path.display()));
        if untracked {
            let add = format!("git -C {} add {SETTINGS_FILE}", dir.display());
            match after {
                After::Edit => warn(format_args!(
                    "{} is a Git repository and Nix only builds files Git tracks; run `{add}` \
                     before `rot apply`",
                    dir.display()
                )),
                After::Stage(_) => bail!(
                    "{} is a Git repository and Nix only builds files Git tracks, so the build \
                     would not see the change\nhint: run `{add}`, then run the command again",
                    dir.display()
                ),
            }
        }
    }
    let After::Stage(mode) = after else {
        note("run `rot apply` to build it for the next boot (`rot apply --now` to switch now)");
        return Ok(None);
    };

    let restore = |e: anyhow::Error| {
        if changed {
            restore_host_file(ctx, &doc.path, doc.original.as_deref());
        }
        e
    };
    let built = build::build(ctx, false)
        .and_then(|b| {
            ctx.check_cancel()?;
            build::verify_host_source(ctx, &b.path)?;
            verify(&b.path)?;
            Ok(b.path)
        })
        .map_err(&restore)?;
    if ctx.cancel.is_cancelled() {
        return Err(restore(Cancelled.into()));
    }
    update::stage_built(ctx, &built, mode).inspect_err(|_| {
        note(format_args!(
            "{} keeps the change; run `rot apply{}` to try staging again",
            doc.path.display(),
            if mode == Mode::Switch { " --now" } else { "" }
        ));
    })?;
    Ok(Some(built))
}

// ---------------------------------------------------------------------------
// Writing files of the host flake
// ---------------------------------------------------------------------------

pub fn read_bytes_opt(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Whether Git tracks `name` in the host flake; `None` when Git is missing
/// or cannot answer (e.g. a repository owned by another user).
pub fn git_tracked(ctx: &Ctx, dir: &Path, name: &str) -> Option<bool> {
    let git = tools::find("git")?;
    let out = Cmd::path(git)
        .arg("-C")
        .arg(dir)
        .args(["ls-files", "--error-unmatch", "--", name])
        .capture(&ctx.cancel)
        .ok()?;
    if out.cancelled {
        return None;
    }
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Replace a file of the host flake atomically. In a directory the user
/// cannot write (root-owned /etc/nixos), the contents are staged in a
/// private temporary file, installed next to the target with `sudo install
/// -T` (keeping the existing owner and mode, else the directory's owner and
/// 0644) and moved over it with `sudo mv -T`.
pub fn write_host_file(ctx: &Ctx, path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow!("{} has no file name", path.display()))?;
    let (mode, uid, gid) = match fs::metadata(path) {
        Ok(m) => (m.mode() & 0o7777, m.uid(), m.gid()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let d = fs::metadata(dir).with_context(|| format!("reading {}", dir.display()))?;
            (0o644, d.uid(), d.gid())
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    if tools::is_root() || writable(dir) {
        return fsutil::atomic_write(path, contents, mode);
    }

    let staged = user_temp(&name, contents)?;
    let next = dir.join(format!(".{name}.rot-{}", std::process::id()));
    let install = Cmd::tool("install")?
        .arg("-m")
        .arg(format!("{mode:o}"))
        .arg("-o")
        .arg(uid.to_string())
        .arg("-g")
        .arg(gid.to_string())
        .args(["-T", "--"])
        .arg(&staged.0)
        .arg(&next)
        .elevate(SUDO);
    run_attached(ctx, &install, &format!("writing {name}"))?;
    let replace = Cmd::tool("mv")?
        .args(["-f", "-T", "--"])
        .arg(&next)
        .arg(path)
        .elevate(SUDO);
    if let Err(e) = run_attached(ctx, &replace, &format!("replacing {name}")) {
        let leftover = std::slice::from_ref(&next);
        let _ = build::sudo_remove(
            &ctx.uncancellable(),
            leftover,
            "removing the temporary file",
        );
        return Err(e);
    }
    Ok(())
}

fn remove_host_file(ctx: &Ctx, path: &Path) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("/"));
    if tools::is_root() || writable(dir) {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
        };
    }
    build::sudo_remove(
        ctx,
        &[path.to_path_buf()],
        &format!("removing {}", path.display()),
    )
}

/// Put a host file back as it was (or remove a file this run created), even
/// after Ctrl-C, and say what happened.
pub fn restore_host_file(ctx: &Ctx, path: &Path, before: Option<&[u8]>) {
    let ctx = ctx.uncancellable();
    let result = match before {
        Some(b) => write_host_file(&ctx, path, b),
        None => remove_host_file(&ctx, path),
    };
    match result {
        Ok(()) => note(format_args!(
            "restored {}; the system is unchanged",
            path.display()
        )),
        Err(e) => warn(format_args!(
            "could not restore {}: {e:#}\nedit it yourself with `rot edit rot`",
            path.display()
        )),
    }
}

// ---------------------------------------------------------------------------
// Showing settings
// ---------------------------------------------------------------------------

/// `rot get [key]`.
pub fn get(ctx: &Ctx, key: Option<Key>) -> Result<()> {
    let dir = ctx.flake_dir()?;
    let doc = Document::load(dir)?;
    let baseline = Baseline::read(ctx);
    let keys: Vec<Key> = key.map_or_else(|| Key::ALL.to_vec(), |k| vec![k]);
    let next_boot = (!baseline.active)
        .then_some(baseline.release.as_ref())
        .flatten();

    let mut rows = vec![[
        "SETTING".to_string(),
        "ROT.JSON".to_string(),
        "ACTIVE".to_string(),
        if next_boot.is_some() {
            "NEXT BOOT".to_string()
        } else {
            String::new()
        },
    ]];
    for k in &keys {
        let explicit = doc.get(k.path()).map_or_else(|| "-".to_string(), show);
        let effective = |r: Option<&ReleaseInfo>, root: Option<&Path>| {
            r.and_then(|r| k.effective(r, root))
                .map_or_else(|| "?".to_string(), |v| show(&v))
        };
        rows.push([
            k.name().to_string(),
            explicit,
            effective(ctx.release.as_ref(), Some(Path::new("/run/current-system"))),
            next_boot.map_or_else(String::new, |r| {
                effective(Some(r), baseline.root.as_deref())
            }),
        ]);
    }
    let widths: Vec<usize> = (0..4)
        .map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    let mut out = vec![format!(
        "Settings in {}{}",
        doc.path.display(),
        if doc.exists() {
            ""
        } else {
            " (the file does not exist yet)"
        }
    )];
    for r in &rows {
        let line = format!(
            "  {}  {}  {}  {}",
            pad(&r[0], widths[0]),
            pad(&r[1], widths[1]),
            pad(&r[2], widths[2]),
            r[3]
        );
        out.push(line.trim_end().to_string());
    }
    out.push(
        "  `-`: not in rot.json; the default applies, or a value set in your .nix files"
            .to_string(),
    );

    let id = baseline
        .generation
        .map_or_else(|| "?".to_string(), |n| n.to_string());
    out.push(String::new());
    match baseline.built_from(&doc) {
        Some(true) => out.push(format!(
            "Generation {id}, the next-boot default, was built from this rot.json."
        )),
        Some(false) => out.push(format!(
            "rot.json has changes that are not built yet; `rot apply` builds them \
             (generation {id} is the next-boot default)."
        )),
        None => out.push(format!(
            "Generation {id} does not record its source, so pending changes cannot be shown."
        )),
    }
    if !baseline.active {
        out.push(format!(
            "Generation {id} is not active yet: reboot, or `rot apply --now`."
        ));
    }
    match Target::load(ctx) {
        Ok(t) => {
            let problems = t.problems(&doc);
            if !problems.is_empty() {
                out.push(String::new());
                out.push("Problems:".to_string());
                out.extend(problems.iter().map(|p| format!("  {p}")));
                out.push(format!("  hint: {EDIT_HINT}"));
            }
        }
        Err(e) => out.push(format!("Not validated: {e:#}")),
    }
    if key.is_none() {
        out.push(String::new());
        out.push(
            "Change with `rot set <setting> <value>`, return to the default with `rot unset \
             <setting>`. Groups: `rot group list`; programs: `rot list packages`; other \
             distributions' packages: `rot pkg list`."
                .to_string(),
        );
    }
    println!("{}", out.join("\n"));
    Ok(())
}

fn group_list(ctx: &Ctx) -> Result<()> {
    let dir = ctx.flake_dir()?;
    let doc = Document::load(dir)?;
    let t = Target::load(ctx)?;
    let desktop = t.configured_desktop(&doc);
    let built = t.baseline.built_document();
    let statuses: Vec<GroupStatus<'_>> = t
        .catalog
        .groups
        .iter()
        .map(|g| t.group_status(&doc, built.as_ref(), g))
        .collect();
    let id_width = statuses.iter().map(|s| s.group.id.len()).max().unwrap_or(0);

    let mut out = vec![format!(
        "Application groups for {} ({} preset) on {}",
        desktop.name,
        desktop.preset.as_str(),
        t.system
    )];
    let mut any_pending = false;
    for c in &t.catalog.categories {
        let members: Vec<&GroupStatus<'_>> = statuses
            .iter()
            .filter(|s| s.group.category == c.id)
            .collect();
        if members.is_empty() {
            continue;
        }
        out.push(String::new());
        out.push(c.name.clone());
        for s in members {
            any_pending |= s.pending;
            let state = format!(
                "{}{}",
                if s.on { "on" } else { "off" },
                if s.pending { "*" } else { "" }
            );
            let origin = match &s.origin {
                Origin::Explicit => "explicit".to_string(),
                Origin::Default => "default".to_string(),
                Origin::Nix => "set in Nix".to_string(),
                Origin::NotApplicable(reason) => format!("not applicable: {reason}"),
            };
            let line = match s.origin {
                Origin::NotApplicable(_) => {
                    format!(
                        "  {}  {}  {} ({origin})",
                        pad(&s.group.id, id_width),
                        pad(&state, 4),
                        s.group.name
                    )
                }
                _ => format!(
                    "  {}  {}  {}  {}",
                    pad(&s.group.id, id_width),
                    pad(&state, 4),
                    pad(&origin, 10),
                    s.group.name
                ),
            };
            out.push(line);
        }
    }
    out.push(String::new());
    if any_pending {
        out.push("* changes with the next `rot apply`".to_string());
    }
    out.push(
        "Change with `rot group enable|disable <group>…`; `rot group reset <group>…` returns to \
         the default. Explicit choices stay when the desktop changes."
            .to_string(),
    );
    println!("{}", out.join("\n"));
    Ok(())
}

/// `rot list desktops|themes|machines`.
pub fn list(ctx: &Ctx, what: ListWhat) -> Result<()> {
    let t = Target::load(ctx)?;
    if what == ListWhat::Packages {
        return packages::list(ctx);
    }
    let doc = match ctx.flake_dir() {
        Ok(dir) => Document::load(dir)?,
        Err(_) => Document {
            path: PathBuf::from(SETTINGS_FILE),
            original: None,
            root: Map::new(),
        },
    };
    let desktop = t.configured_desktop(&doc);
    let current = |key: Key| -> Option<String> {
        doc.get(key.path()).map(show).or_else(|| {
            t.baseline
                .release
                .as_ref()
                .and_then(|r| key.effective(r, t.baseline.root.as_deref()))
                .map(|v| show(&v))
        })
    };
    let mark = |yes: bool| if yes { "*" } else { " " };
    let mut out = Vec::new();
    match what {
        ListWhat::Desktops => {
            let w = t
                .catalog
                .desktops
                .iter()
                .map(|d| d.id.len())
                .max()
                .unwrap_or(0);
            let nw = t
                .catalog
                .desktops
                .iter()
                .map(|d| d.name.chars().count())
                .max()
                .unwrap_or(0);
            out.push(format!("Desktop profiles on {} (* = configured)", t.system));
            for d in &t.catalog.desktops {
                let mut line = format!(
                    "  {} {}  {}  {}, {} preset, {} login",
                    mark(d.id == desktop.id),
                    pad(&d.id, w),
                    pad(&d.name, nw),
                    d.display_name(),
                    d.preset.as_str(),
                    d.login
                );
                if !d.supports(&t.system) {
                    line.push_str(&format!(" (not available on {})", t.system));
                }
                out.push(line);
            }
            out.push(String::new());
            out.push(
                "Change with `rot set desktop <id>`; one desktop is installed at a time."
                    .to_string(),
            );
        }
        ListWhat::Themes => {
            let theme = current(Key::Theme).unwrap_or_else(|| desktop.default_theme.clone());
            let mode = current(Key::Mode).unwrap_or_else(|| "dark".to_string());
            let w = t
                .catalog
                .themes
                .iter()
                .map(|x| x.id.len())
                .max()
                .unwrap_or(0);
            out.push(format!(
                "Themes for {} (* = configured; default mode: {mode})",
                desktop.name
            ));
            for x in &t.catalog.themes {
                let mut line = format!(
                    "  {} {}  {}: {}",
                    mark(x.id == theme),
                    pad(&x.id, w),
                    x.name,
                    x.description
                );
                if !t.catalog.theme_applicable(desktop, &x.id) {
                    line.push_str(&format!(" (not offered for {})", desktop.name));
                } else if x.id == desktop.default_theme {
                    line.push_str(" (the desktop's default)");
                }
                out.push(line);
            }
            out.push(String::new());
            out.push(
                "Change with `rot set theme <id>`. The rot theme's colours come from a palette \
                 and an accent: `rot theme list`, `rot theme set <palette> [--accent <accent>]`. \
                 `rot set mode dark|light` changes the system default (new sessions, login \
                 screen, boot splash); `rot theme dark|light` switches only your own session, \
                 at once and without a rebuild."
                    .to_string(),
            );
        }
        ListWhat::Packages => {}
        ListWhat::Machines => {
            let machine = current(Key::Machine);
            let w = t
                .catalog
                .machines
                .iter()
                .map(|m| m.id.len())
                .max()
                .unwrap_or(0);
            out.push(format!(
                "Machine profiles for {} (* = configured)",
                t.platform
            ));
            for m in t
                .catalog
                .machines
                .iter()
                .filter(|m| m.platform == t.platform)
            {
                out.push(format!(
                    "  {} {}  {}{}",
                    mark(machine.as_deref() == Some(m.id.as_str())),
                    pad(&m.id, w),
                    m.name,
                    if m.laptop { " (laptop)" } else { "" }
                ));
            }
            let others: Vec<String> = t
                .catalog
                .machines
                .iter()
                .filter(|m| m.platform != t.platform)
                .map(|m| format!("{} ({})", m.id, m.platform))
                .collect();
            if !others.is_empty() {
                out.push(format!("  Other platforms: {}", others.join(", ")));
            }
            out.push(String::new());
            out.push(
                "Change with `rot set machine <id>`; `rot unset machine` uses no profile. \
                 Detection alone is not proof of support: see /run/current-system/sw/share/doc/rot/hardware.md."
                    .to_string(),
            );
        }
    }
    println!("{}", out.join("\n"));
    Ok(())
}

// ---------------------------------------------------------------------------
// rot option: any NixOS option of this host
// ---------------------------------------------------------------------------

/// What `rot option` reads from the evaluation.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct OptionInfo {
    found: bool,
    /// Option names below a non-option path.
    children: Vec<String>,
    description: Option<String>,
    r#type: Option<String>,
    default: Option<String>,
    example: Option<String>,
    /// Pretty-printed value; `null` when unset, `false` when it failed.
    value: Value,
    read_only: bool,
    declarations: Vec<String>,
    definitions: Vec<String>,
    host_source: Option<String>,
}

/// Split an option name at dots; `"..."` quotes a component with dots,
/// e.g. `fileSystems."/boot".device`.
fn option_path(name: &str) -> Result<Vec<String>> {
    let bad = || {
        usage(format!(
            "invalid option name {name:?}; write it like services.openssh.enable, quoting \
             components with dots: fileSystems.\"/boot\".device"
        ))
    };
    let mut out = Vec::new();
    let mut chars = name.chars().peekable();
    loop {
        let mut part = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next() {
                    None => return Err(bad()),
                    Some('"') => break,
                    Some('\\') => part.push(chars.next().ok_or_else(bad)?),
                    Some(c) => part.push(c),
                }
            }
            if !matches!(chars.peek(), None | Some('.')) {
                return Err(bad());
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == '.' {
                    break;
                }
                part.push(c);
                chars.next();
            }
        }
        if part.is_empty() || part.chars().any(char::is_control) {
            return Err(bad());
        }
        out.push(part);
        match chars.next() {
            None => return Ok(out),
            Some('.') => {}
            Some(_) => return Err(bad()),
        }
    }
}

/// The function `rot option` applies to `nixosConfigurations."<host>"`.
/// It walks `options` (descending into submodules, skipping the attribute
/// name or list index of `attrsOf`/`listOf` options), and returns plain
/// strings only, so no value needs to be serializable as JSON.
fn option_expr(path: &[String]) -> String {
    let path = path
        .iter()
        .map(|p| nix_str(p))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        r#"sys:
let
  lib = sys.lib;
  path = [ {path} ];
  base = t: if t.name == "nullOr" then base t.nestedTypes.elemType else t;
  sub = opt: names:
    let
      t = base opt.type;
      subs = opt.type.getSubOptions opt.loc;
      rest = if builtins.elem t.name [ "attrsOf" "lazyAttrsOf" "listOf" ] then builtins.tail names else names;
    in
    if builtins.attrNames subs == [ ] || rest == [ ] && names != rest then null else walk subs rest;
  walk = node: names:
    if names == [ ] then node
    else if lib.isOption node then sub node names
    else if builtins.isAttrs node && node ? ${{builtins.head names}} then walk node.${{builtins.head names}} (builtins.tail names)
    else null;
  opt = walk sys.options path;
  pretty = v: let r = builtins.tryEval (lib.generators.toPretty {{ }} v); in if r.success then r.value else "<cannot be shown>";
  literal = v: if builtins.isAttrs v && v ? _type && v ? text then v.text else pretty v;
  missing = {{ __rotMissing = true; }};
  value =
    let
      r = builtins.tryEval (
        let v = lib.attrByPath path missing sys.config; in
        if builtins.isAttrs v && v ? __rotMissing then null else lib.generators.toPretty {{ }} v
      );
    in
    if r.success then r.value else false;
  source = sys.config.rot.host.source or null;
in
if opt == null then {{ found = false; }}
else if !(lib.isOption opt) then {{ found = false; children = builtins.attrNames opt; }}
else {{
  found = true;
  description = let d = opt.description or null; in if builtins.isAttrs d then d.text or null else d;
  type = opt.type.description or opt.type.name;
  default = if opt ? defaultText then literal opt.defaultText else if opt ? default then pretty opt.default else null;
  example = if opt ? example then literal opt.example else null;
  inherit value;
  readOnly = opt.readOnly or false;
  declarations = map toString (opt.declarations or [ ]);
  definitions = map toString (opt.files or [ ]);
  hostSource = if source == null then null else toString source;
}}
"#
    )
}

/// `rot option <name>`.
pub fn option(ctx: &Ctx, name: &str) -> Result<()> {
    let path = option_path(name)?;
    let dir = ctx.flake_dir()?;
    let host = ctx.host()?;
    let flake = build::flake_ref(dir)?;
    let installable = format!("{flake}#nixosConfigurations.\"{host}\"");
    note(format_args!("evaluating {name} for {host} (offline)"));
    let out = Cmd::tool("nix")?
        .args([
            "--extra-experimental-features",
            "nix-command flakes",
            "eval",
            "--json",
        ])
        .arg(&installable)
        .arg("--apply")
        .arg(option_expr(&path))
        .args(["--no-update-lock-file", "--offline"])
        .own_process_group()
        .capture(&ctx.cancel)?;
    if out.cancelled || ctx.cancel.is_cancelled() {
        return Err(Cancelled.into());
    }
    if !out.success() {
        bail!(
            "{}\nhint: `rot doctor` checks the configuration; `rot build` downloads inputs that \
             are not in the store yet",
            out.describe_failure("evaluating the option")
        );
    }
    let info: OptionInfo =
        serde_json::from_slice(&out.stdout).context("reading nix eval output")?;
    if !info.found {
        if info.children.is_empty() {
            bail!("{name} is not an option of this host");
        }
        let mut lines = vec![format!("{name} is a set of options:")];
        let shown = 60;
        for c in info.children.iter().take(shown) {
            lines.push(format!("  {name}.{c}"));
        }
        if info.children.len() > shown {
            lines.push(format!("  … and {} more", info.children.len() - shown));
        }
        println!("{}", lines.join("\n"));
        return Ok(());
    }

    let host_dir = dir.display().to_string();
    let local = |p: &str| -> String {
        match info.host_source.as_deref() {
            Some(src) if p.starts_with(src) => format!("{host_dir}{}", &p[src.len()..]),
            _ => p.to_string(),
        }
    };
    let mut lines = vec![name.to_string()];
    let field = |label: &str, text: &str, lines: &mut Vec<String>| {
        const MAX: usize = 40;
        let mut it = text.lines();
        lines.push(format!("  {label:<10}{}", it.next().unwrap_or("")));
        let rest: Vec<&str> = it.collect();
        for l in rest.iter().take(MAX) {
            lines.push(format!("  {:<10}{l}", ""));
        }
        if rest.len() > MAX {
            lines.push(format!("  {:<10}… {} more lines", "", rest.len() - MAX));
        }
    };
    if let Some(t) = &info.r#type {
        field("Type", t, &mut lines);
    }
    match &info.value {
        Value::String(v) => field("Value", v, &mut lines),
        Value::Null => field("Value", "(not set)", &mut lines),
        _ => field("Value", "(could not be evaluated)", &mut lines),
    }
    if let Some(d) = &info.default {
        field("Default", d, &mut lines);
    }
    if let Some(e) = &info.example {
        field("Example", e, &mut lines);
    }
    if info.read_only {
        field("Read-only", "yes", &mut lines);
    }
    for (label, files) in [
        ("Declared", &info.declarations),
        ("Defined", &info.definitions),
    ] {
        for (i, f) in files.iter().enumerate() {
            field(if i == 0 { label } else { "" }, &local(f), &mut lines);
        }
    }
    if let Some(d) = info
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        lines.push(String::new());
        lines.extend(d.lines().map(|l| format!("  {l}").trim_end().to_string()));
    }
    println!("{}", lines.join("\n"));
    Ok(())
}
