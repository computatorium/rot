//! rot.json and the commands built on it: `rot set|unset|get`, `rot group`
//! and `rot list`.

mod show;
mod target;

use self::show::group_list;
pub use self::show::{get, list};
pub use self::target::{Baseline, Target, report_problems};

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Map, Value};

use crate::common::fsutil;
use crate::common::release::ReleaseInfo;

use super::Ctx;
use super::autoupdate;
use super::build::{self, Mode, Proposed, StageArgs};
use super::hostfile::{git_tracked, restore_host_file, write_host_file};
use super::packages;
use super::palettes::Appearance;
use super::system;
use super::update;
use super::util::{Cancelled, note, take_lock, usage, warn};

/// The settings file inside the host flake.
pub const SETTINGS_FILE: &str = "rot.json";
pub use crate::install::catalog::CATALOG_JSON;

/// Where to fix a broken rot.json by hand.
pub const EDIT_HINT: &str = "fix it with `rot unset <setting>`, `rot group reset <group>` or \
                         `rot edit rot`";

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

    /// Return groups to the desktop's defaults, then build and prepare the next boot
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
        let original = fsutil::read_bytes_opt(&path)?;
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
    let release = ReleaseInfo::of_generation(built)?;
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
        let seen = system::host_source(built).and_then(|src| {
            fsutil::read_bytes_opt(&src.join(SETTINGS_FILE))
                .ok()
                .flatten()
        });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_the_command_line() {
        assert_eq!(Key::ALL.as_slice(), Key::value_variants());
        for k in Key::ALL {
            let v = k.to_possible_value().unwrap();
            assert_eq!(v.get_name(), k.name());
        }
    }
}
