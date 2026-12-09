//! `wm.toml`: rot-wm's own configuration component.
//!
//! Layers, lowest first: the compiled-in defaults (`data/wm.toml`, also
//! installed as `/usr/share/rot/wm.toml`), `/etc/rot/wm.toml`,
//! `~/.config/rot/wm.toml`. They merge key by key through
//! [`rot_core::config::component_from_layers`], which also migrates old
//! schemas and rejects unknown keys. [`Config::validate`] then turns every
//! string (key combos, actions, layouts, modes) into typed values and
//! reports all problems at once; the caller keeps the last good config on
//! error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rot_core::config::{Component, component_from_layers};
use rot_layout::{LayoutMode, LayoutParams, Rule};
use serde::Deserialize;

use crate::action::{Action, KeyCombo, LayoutName};

/// The compiled-in default layer.
pub const DEFAULTS: &str = include_str!("../data/wm.toml");

/// Current schema of `wm.toml`.
pub const SCHEMA: i64 = 2;

const COMPONENT: Component<'static> = Component {
    name: "wm",
    schema: SCHEMA,
    migrations: &[
        // 0 → 1: files written before versioning had no `schema` key.
        |_| {},
        // 1 → 2: `general.dpms_timeout` became `idle.dpms_after`.
        migrate_dpms_timeout,
    ],
};

/// 1 → 2: `general.dpms_timeout` moved to `idle.dpms_after`. A value below
/// the default `lock_after` (600 s) also lowers `lock_after` to it, so the
/// old file keeps validating (the screen used to blank first and swayidle
/// locked at 600 s; now it locks when it blanks).
fn migrate_dpms_timeout(t: &mut toml::Table) {
    use toml::Value;
    let Some(Value::Table(g)) = t.get_mut("general") else {
        return;
    };
    let Some(old) = g.remove("dpms_timeout") else {
        return;
    };
    let secs = old.as_integer();
    let idle = t
        .entry("idle")
        .or_insert_with(|| Value::Table(toml::Table::new()));
    let Value::Table(idle) = idle else { return };
    idle.entry("dpms_after").or_insert(old);
    if let Some(n) = secs
        && (1..600).contains(&n)
    {
        idle.entry("lock_after").or_insert(Value::Integer(n));
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub idle: Idle,
    pub input: Input,
    #[serde(default)]
    pub output: Vec<OutputConfig>,
    #[serde(default)]
    pub rule: Vec<Rule>,
    pub bindings: BTreeMap<String, String>,
    pub autostart: Autostart,
    pub xwayland: Xwayland,
}

/// Programs started once after the session is up (argument strings,
/// split like `spawn`; never a shell).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Autostart {
    pub commands: Vec<String>,
}

/// XWayland: started eagerly once the Wayland socket exists, or not at all.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Xwayland {
    pub enable: bool,
    /// Client scale for X11 windows (X11 apps see `scale` × logical px).
    pub scale: f64,
}

/// Variable refresh rate policy of an output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VrrMode {
    #[default]
    Off,
    On,
    /// Only while a fullscreen window is shown on the output.
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    pub gaps_inner: f64,
    pub gaps_outer: f64,
    pub smart_gaps: bool,
    pub border_width: f64,
    pub tags: Vec<String>,
    pub layout: LayoutName,
    pub tag_layouts: BTreeMap<String, LayoutName>,
    pub master_ratio: f64,
    pub master_count: u32,
    pub cycle_layouts: Vec<LayoutName>,
    /// Let fullscreen windows that ask for it (wp-tearing-control) tear.
    pub allow_tearing: bool,
    /// Start rendering this long before the next vblank (0 = right after
    /// the previous one). Trades GPU headroom for input-to-photon latency.
    pub render_delay_ms: u32,
}

/// Idle handling: lock, then power the outputs off.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Idle {
    /// Run `lock_command` after this many seconds without input (0 = never).
    pub lock_after: u32,
    /// Power outputs off after this many idle seconds (0 = never); any
    /// input wakes them. At least `lock_after` when both are set.
    pub dpms_after: u32,
    /// Argument string like `spawn` (no shell).
    pub lock_command: String,
    /// Lock the session before the system suspends (logind delay inhibitor).
    pub lock_before_sleep: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub keyboard: Keyboard,
    pub pointer: Pointer,
    pub cursor: Cursor,
    pub gestures: Gestures,
    /// Per-device keymaps (first match by device name wins).
    #[serde(default)]
    pub keyboard_device: Vec<KeyboardDevice>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    /// XCursor theme (exported as XCURSOR_THEME).
    pub theme: String,
    /// Logical size in px (exported as XCURSOR_SIZE).
    pub size: u32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gestures {
    /// Horizontal touchpad swipe with this many fingers switches tags
    /// (0 = off).
    pub tag_swipe_fingers: u32,
    /// Only while Super is held (otherwise the swipe goes to the client).
    pub tag_swipe_super: bool,
}

/// A keymap for keyboards whose name matches `name` (rule pattern:
/// `exact`, `prefix*`, `*suffix`, `*contains*`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyboardDevice {
    pub name: String,
    #[serde(default)]
    pub model: String,
    pub layout: String,
    #[serde(default)]
    pub variant: String,
    #[serde(default)]
    pub options: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyboard {
    pub rules: String,
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccelProfile {
    Adaptive,
    Flat,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pointer {
    pub accel_speed: f64,
    pub accel_profile: AccelProfile,
    pub natural_scroll: bool,
    pub tap: bool,
    pub left_handed: bool,
}

/// Output transform, as named in the config.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum OutputTransform {
    #[default]
    #[serde(rename = "normal")]
    Normal,
    #[serde(rename = "90")]
    R90,
    #[serde(rename = "180")]
    R180,
    #[serde(rename = "270")]
    R270,
    #[serde(rename = "flipped")]
    Flipped,
    #[serde(rename = "flipped-90")]
    Flipped90,
    #[serde(rename = "flipped-180")]
    Flipped180,
    #[serde(rename = "flipped-270")]
    Flipped270,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    pub name: String,
    /// `false` leaves the display dark (its windows move to the others).
    #[serde(default)]
    pub enable: Option<bool>,
    /// `WxH`, `WxH@Hz` or `preferred`.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub position: Option<(i32, i32)>,
    #[serde(default)]
    pub transform: Option<OutputTransform>,
    #[serde(default)]
    pub vrr: Option<VrrMode>,
}

/// A requested mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModeSpec {
    pub width: u16,
    pub height: u16,
    /// Refresh in Hz, if given.
    pub refresh: Option<f64>,
}

/// Parse `WxH`, `WxH@Hz` (`preferred` is `None`).
pub fn parse_mode(s: &str) -> Result<Option<ModeSpec>, String> {
    if s == "preferred" {
        return Ok(None);
    }
    let err = || format!("mode {s:?}: expected WIDTHxHEIGHT, WIDTHxHEIGHT@HZ or \"preferred\"");
    let (size, refresh) = match s.split_once('@') {
        Some((a, b)) => {
            let hz = b.trim_end_matches("Hz").parse::<f64>().map_err(|_| err())?;
            if !(1.0..=1000.0).contains(&hz) {
                return Err(err());
            }
            (a, Some(hz))
        }
        None => (s, None),
    };
    let (w, h) = size.split_once('x').ok_or_else(err)?;
    let (width, height) = (
        w.parse::<u16>().map_err(|_| err())?,
        h.parse::<u16>().map_err(|_| err())?,
    );
    if width == 0 || height == 0 {
        return Err(err());
    }
    Ok(Some(ModeSpec {
        width,
        height,
        refresh,
    }))
}

/// A validated binding.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub combo: KeyCombo,
    pub action: Action,
}

/// The typed, validated form the compositor runs on.
#[derive(Clone, Debug, PartialEq)]
pub struct Validated {
    pub raw: Config,
    pub bindings: Vec<Binding>,
    /// Layout per tag (index = tag).
    pub tag_layouts: Vec<LayoutMode>,
    pub outputs: Vec<(OutputConfig, Option<ModeSpec>)>,
    /// `[autostart] commands` as argument vectors.
    pub autostart: Vec<Vec<String>>,
    /// `idle.lock_command` as an argument vector.
    pub lock_command: Vec<String>,
}

impl Validated {
    /// Layout params every tag starts with.
    pub fn params(&self) -> LayoutParams {
        let g = &self.raw.general;
        LayoutParams {
            master_count: g.master_count,
            master_ratio: g.master_ratio,
            gaps_inner: g.gaps_inner,
            gaps_outer: g.gaps_outer,
            smart_gaps: g.smart_gaps,
        }
    }

    pub fn tag_count(&self) -> u8 {
        u8::try_from(self.raw.general.tags.len()).unwrap_or(1)
    }

    pub fn output(&self, name: &str) -> Option<&(OutputConfig, Option<ModeSpec>)> {
        self.outputs.iter().find(|(o, _)| o.name == name)
    }

    /// The compiled-in defaults (always valid; guarded by a test).
    #[allow(clippy::panic)] // compiled-in data; `defaults_validate_and_bind_the_documented_keys` checks it
    pub fn defaults() -> Validated {
        from_layers(&[]).unwrap_or_else(|e| panic!("built-in wm.toml is invalid: {}", e.join("; ")))
    }
}

impl Config {
    /// Semantic validation; every problem is reported with its key path.
    pub fn validate(self) -> Result<Validated, Vec<String>> {
        let mut errs = Vec::new();
        let g = &self.general;
        let n = g.tags.len();
        if !(1..=32).contains(&n) {
            errs.push(format!("general.tags: need 1..=32 tags, got {n}"));
        }
        for (i, t) in g.tags.iter().enumerate() {
            if t.trim().is_empty() {
                errs.push(format!("general.tags[{i}]: empty tag name"));
            }
        }
        for (k, v) in [("gaps_inner", g.gaps_inner), ("gaps_outer", g.gaps_outer)] {
            if !(0.0..=256.0).contains(&v) {
                errs.push(format!("general.{k}: must be 0..=256, got {v}"));
            }
        }
        if !(0.0..=64.0).contains(&g.border_width) {
            errs.push(format!(
                "general.border_width: must be 0..=64, got {}",
                g.border_width
            ));
        }
        if !(0.05..=0.95).contains(&g.master_ratio) {
            errs.push(format!(
                "general.master_ratio: must be 0.05..=0.95, got {}",
                g.master_ratio
            ));
        }
        if g.master_count > 32 {
            errs.push("general.master_count: must be 0..=32".into());
        }
        if g.cycle_layouts.is_empty() {
            errs.push("general.cycle_layouts: must name at least one layout".into());
        }
        let mut tag_layouts = vec![g.layout.0; n.clamp(1, 32)];
        for (k, l) in &g.tag_layouts {
            let slot = k
                .parse::<usize>()
                .ok()
                .filter(|i| (1..=n).contains(i))
                .and_then(|i| tag_layouts.get_mut(i - 1));
            match slot {
                Some(slot) => *slot = l.0,
                None => errs.push(format!(
                    "general.tag_layouts.{k}: not a tag number (1..={n})"
                )),
            }
        }

        let kb = &self.input.keyboard;
        if !(0..=1000).contains(&kb.repeat_rate) {
            errs.push("input.keyboard.repeat_rate: must be 0..=1000".into());
        }
        if !(1..=10_000).contains(&kb.repeat_delay) {
            errs.push("input.keyboard.repeat_delay: must be 1..=10000 ms".into());
        }
        let p = &self.input.pointer;
        if !(-1.0..=1.0).contains(&p.accel_speed) {
            errs.push("input.pointer.accel_speed: must be -1.0..=1.0".into());
        }
        let cur = &self.input.cursor;
        if !(8..=256).contains(&cur.size) {
            errs.push(format!(
                "input.cursor.size: must be 8..=256, got {}",
                cur.size
            ));
        }
        if cur.theme.trim().is_empty() || cur.theme.contains('/') {
            errs.push(format!(
                "input.cursor.theme: not a theme name: {:?}",
                cur.theme
            ));
        }
        let gf = self.input.gestures.tag_swipe_fingers;
        if gf != 0 && !(3..=5).contains(&gf) {
            errs.push(format!(
                "input.gestures.tag_swipe_fingers: must be 0 (off) or 3..=5, got {gf}"
            ));
        }
        for (i, d) in self.input.keyboard_device.iter().enumerate() {
            if d.name.is_empty() {
                errs.push(format!("input.keyboard_device[{i}].name: empty"));
            }
            if d.layout.is_empty() {
                errs.push(format!("input.keyboard_device[{i}].layout: empty"));
            }
        }
        if g.render_delay_ms > 50 {
            errs.push(format!(
                "general.render_delay_ms: must be 0..=50, got {}",
                g.render_delay_ms
            ));
        }
        let i = &self.idle;
        for (key, v) in [("lock_after", i.lock_after), ("dpms_after", i.dpms_after)] {
            if v != 0 && v < 10 {
                errs.push(format!(
                    "idle.{key}: must be 0 (never) or at least 10 s, got {v}"
                ));
            }
        }
        if i.lock_after != 0 && i.dpms_after != 0 && i.dpms_after < i.lock_after {
            errs.push(format!(
                "idle.dpms_after: must be at least idle.lock_after ({} s), got {}",
                i.lock_after, i.dpms_after
            ));
        }
        let mut lock_command = Vec::new();
        match crate::action::split_words(&i.lock_command) {
            Ok(v) if !v.is_empty() => lock_command = v,
            Ok(_) => errs.push("idle.lock_command: empty".into()),
            Err(e) => errs.push(format!("idle.lock_command: {e}")),
        }
        let xs = self.xwayland.scale;
        if !(1.0..=4.0).contains(&xs) {
            errs.push(format!("xwayland.scale: must be 1..=4, got {xs}"));
        }
        let mut autostart = Vec::new();
        for (i, c) in self.autostart.commands.iter().enumerate() {
            match crate::action::split_words(c) {
                Ok(v) if !v.is_empty() => autostart.push(v),
                Ok(_) => errs.push(format!("autostart.commands[{i}]: empty command")),
                Err(e) => errs.push(format!("autostart.commands[{i}]: {e}")),
            }
        }

        let mut outputs = Vec::new();
        for (i, o) in self.output.iter().enumerate() {
            if o.name.is_empty() {
                errs.push(format!("output[{i}].name: empty"));
            }
            if self.output.iter().take(i).any(|p| p.name == o.name) {
                errs.push(format!("output[{i}].name: {:?} configured twice", o.name));
            }
            if let Some(s) = o.scale
                && !(0.25..=8.0).contains(&s)
            {
                errs.push(format!("output[{i}].scale: must be 0.25..=8, got {s}"));
            }
            match o.mode.as_deref().map(parse_mode).transpose() {
                Ok(m) => outputs.push((o.clone(), m.flatten())),
                Err(e) => errs.push(format!("output[{i}].{e}")),
            }
        }

        let mut bindings: Vec<Binding> = Vec::new();
        for (k, v) in &self.bindings {
            let combo = match k.parse::<KeyCombo>() {
                Ok(c) => c,
                Err(e) => {
                    errs.push(format!("bindings: {e}"));
                    continue;
                }
            };
            let action = match v.parse::<Action>() {
                Ok(a) => a,
                Err(e) => {
                    errs.push(format!("bindings.{k:?}: {e}"));
                    continue;
                }
            };
            if let Some(other) = bindings.iter().find(|b| b.combo == combo) {
                errs.push(format!(
                    "bindings.{k:?}: same key combination as {} (spelled differently)",
                    other.combo
                ));
                continue;
            }
            if action != Action::None {
                bindings.push(Binding { combo, action });
            }
        }
        // A binding to a tag beyond the configured count is a mistake.
        for b in &bindings {
            if let Action::View(t)
            | Action::ToggleView(t)
            | Action::MoveToTag(t)
            | Action::ToggleTag(t) = b.action
                && usize::from(t) >= n
            {
                errs.push(format!(
                    "bindings.\"{}\": tag {} does not exist ({n} tags configured)",
                    b.combo,
                    t + 1
                ));
            }
        }

        if errs.is_empty() {
            Ok(Validated {
                raw: self,
                bindings,
                tag_layouts,
                outputs,
                autostart,
                lock_command,
            })
        } else {
            Err(errs)
        }
    }
}

/// Merge the defaults with `layers` (file, text; lowest priority first)
/// and validate.
pub fn from_layers(layers: &[(Option<&Path>, &str)]) -> Result<Validated, Vec<String>> {
    let mut all: Vec<(Option<&Path>, &str)> = vec![(None, DEFAULTS)];
    all.extend_from_slice(layers);
    let cfg: Config = component_from_layers(&COMPONENT, &all)
        .map_err(|inv| inv.0.iter().map(ToString::to_string).collect::<Vec<_>>())?;
    cfg.validate()
}

/// Where the layers live.
#[derive(Clone, Debug)]
pub struct Paths {
    pub machine: PathBuf,
    pub user: Option<PathBuf>,
}

impl Paths {
    /// `/etc/rot/wm.toml` and `$XDG_CONFIG_HOME/rot/wm.toml`, or an
    /// explicit user file.
    pub fn standard(user_override: Option<PathBuf>) -> Paths {
        let user = user_override.or_else(|| {
            rot_sys::fsutil::xdg_config_home()
                .ok()
                .map(|d| d.join("rot/wm.toml"))
        });
        Paths {
            machine: PathBuf::from("/etc/rot/wm.toml"),
            user,
        }
    }

    /// Read every layer from disk and validate. Missing files are empty.
    pub fn load(&self) -> Result<Validated, Vec<String>> {
        let read = |p: &Path| -> Result<String, String> {
            rot_sys::fsutil::read_opt(p)
                .map(Option::unwrap_or_default)
                .map_err(|e| format!("{}: {e:#}", p.display()))
        };
        let machine = read(&self.machine).map_err(|e| vec![e])?;
        let user = match &self.user {
            Some(p) => read(p).map_err(|e| vec![e])?,
            None => String::new(),
        };
        let mut layers: Vec<(Option<&Path>, &str)> = vec![(Some(&self.machine), &machine)];
        if let Some(p) = &self.user {
            layers.push((Some(p), &user));
        }
        validate_layers(&layers)
    }
}

/// Everything the compositor checks on (re)load, for the layers above the
/// built-in defaults: schema, semantics and the xkb keymaps. Other programs
/// (Rot Settings) call this before writing `wm.toml`.
pub fn validate_layers(layers: &[(Option<&Path>, &str)]) -> Result<Validated, Vec<String>> {
    let v = from_layers(layers)?;
    check_keymap(&v.raw.input.keyboard)?;
    for d in &v.raw.input.keyboard_device {
        check_keymap(&d.as_keyboard(&v.raw.input.keyboard))?;
    }
    Ok(v)
}

/// [`validate_layers`] for a single user file over the defaults.
pub fn validate_config_text(text: &str) -> Result<(), Vec<String>> {
    validate_layers(&[(None, text)]).map(|_| ())
}

impl KeyboardDevice {
    /// The device keymap with repeat settings from `[input.keyboard]`.
    pub fn as_keyboard(&self, base: &Keyboard) -> Keyboard {
        Keyboard {
            rules: base.rules.clone(),
            model: self.model.clone(),
            layout: self.layout.clone(),
            variant: self.variant.clone(),
            options: self.options.clone(),
            ..base.clone()
        }
    }
}

impl Validated {
    /// The keymap for a keyboard device name (`[[input.keyboard_device]]`,
    /// else `[input.keyboard]`).
    pub fn keymap_for(&self, device: &str) -> Keyboard {
        let base = &self.raw.input.keyboard;
        self.raw
            .input
            .keyboard_device
            .iter()
            .find(|d| rot_layout::Pattern::parse(&d.name).matches(device))
            .map(|d| d.as_keyboard(base))
            .unwrap_or_else(|| base.clone())
    }
}

/// Compile the configured keymap once so a typo in a layout name is a
/// config error, not a dead keyboard.
pub fn check_keymap(kb: &Keyboard) -> Result<(), Vec<String>> {
    use xkbcommon::xkb;
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let opts = (!kb.options.is_empty()).then(|| kb.options.clone());
    match xkb::Keymap::new_from_names(
        &ctx,
        &kb.rules,
        &kb.model,
        &kb.layout,
        &kb.variant,
        opts,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    ) {
        Some(_) => Ok(()),
        None => Err(vec![format!(
            "input.keyboard: xkb could not compile layout {:?} variant {:?} options {:?}",
            kb.layout, kb.variant, kb.options
        )]),
    }
}

