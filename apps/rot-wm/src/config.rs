use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rot_core::config::{Migrations, component_from_layers};
use rot_core::schema::Schema;
use rot_layout::{
    LayoutMode, LayoutParams, Pattern, Position, Rule, RuleActions, RuleMatch, Tags, WindowKind,
};
use serde::Deserialize;

use crate::action::{Action, KeyCombo, LayoutName};

pub const SCHEMA: &str = include_str!("../data/wm.schema.toml");

pub const MIGRATIONS: Migrations<'static> = &[
    migrate_dpms_timeout,
    migrate_layouts,
    migrate_rule_tags,
    migrate_swipe_fingers,
    migrate_pointer,
    migrate_capture,
];

const DEFAULT_TAGS: usize = 9;

const CAPTURE_CLIENT: &str = "/usr/bin/rot-capture";
const RETIRED_CAPTURE_CLIENT: &str = "/usr/bin/grim";

fn migrate_capture(t: &mut toml::Table) {
    use toml::Value;
    t.remove("screenshot");
    if let Some(Value::Table(privacy)) = t.get_mut("privacy")
        && let Some(Value::Array(clients)) = privacy.get_mut("trusted_clients")
    {
        clients.retain(|c| c.as_str() != Some(RETIRED_CAPTURE_CLIENT));
        if !clients.iter().any(|c| c.as_str() == Some(CAPTURE_CLIENT)) {
            clients.push(Value::String(CAPTURE_CLIENT.to_string()));
        }
    }
    let Some(Value::Table(bindings)) = t.get_mut("bindings") else {
        return;
    };
    for (_, v) in bindings.iter_mut() {
        let Value::String(action) = v else {
            continue;
        };
        let renamed = match action.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["screenshot", "area"] => "capture region",
            ["screenshot", "window"] => "capture window",
            ["screenshot", "output"] => "capture output",
            _ => continue,
        };
        *v = Value::String(renamed.to_string());
    }
}

fn migrate_pointer(t: &mut toml::Table) {
    use toml::Value;
    let Some(Value::Table(input)) = t.get_mut("input") else {
        return;
    };
    let Some(Value::Table(old)) = input.remove("pointer") else {
        return;
    };
    for (device, keys) in [
        (
            "mouse",
            &[
                "natural_scroll",
                "accel_profile",
                "accel_speed",
                "left_handed",
            ][..],
        ),
        (
            "touchpad",
            &[
                "natural_scroll",
                "tap",
                "accel_profile",
                "accel_speed",
                "left_handed",
            ][..],
        ),
    ] {
        let entry = input
            .entry(device)
            .or_insert_with(|| Value::Table(toml::Table::new()));
        let Value::Table(table) = entry else {
            continue;
        };
        for key in keys {
            if let Some(v) = old.get(*key) {
                table.entry(*key).or_insert_with(|| v.clone());
            }
        }
    }
}

fn migrate_swipe_fingers(t: &mut toml::Table) {
    use toml::Value;
    let fingers = t
        .get_mut("input")
        .and_then(|i| i.get_mut("gestures"))
        .and_then(Value::as_table_mut)
        .and_then(|g| g.get_mut("tag_swipe_fingers"));
    if let Some(v) = fingers
        && let Value::Integer(n) = *v
    {
        *v = Value::String(n.to_string());
    }
}

fn migrate_rule_tags(t: &mut toml::Table) {
    use toml::Value;
    let names: Vec<String> = match t
        .get("general")
        .and_then(|g| g.get("tags"))
        .and_then(Value::as_array)
    {
        Some(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        None => (1..=DEFAULT_TAGS).map(|n| n.to_string()).collect(),
    };
    let Some(Value::Array(rules)) = t.get_mut("rule") else {
        return;
    };
    for rule in rules.iter_mut().filter_map(Value::as_table_mut) {
        let Some(Value::Integer(bits)) = rule.get("tags") else {
            continue;
        };
        let bits = *bits;
        let picked = names
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < 32 && (bits >> i) & 1 == 1)
            .map(|(_, n)| Value::String(n.clone()))
            .collect();
        rule.insert("tags".into(), Value::Array(picked));
    }
}

fn migrate_layouts(t: &mut toml::Table) {
    use toml::Value;
    let Some(Value::Table(input)) = t.get_mut("input") else {
        return;
    };
    let Some(Value::Table(kb)) = input.get_mut("keyboard") else {
        return;
    };
    let text = |v: Option<Value>| match v {
        Some(Value::String(s)) => s,
        _ => String::new(),
    };
    let layout = kb.remove("layout");
    let variant = text(kb.remove("variant"));
    let Some(Value::String(layout)) = layout else {
        return;
    };
    if kb.contains_key("layouts") {
        return;
    }
    let mut variants = variant.split(',');
    let rows: Vec<Value> = layout
        .split(',')
        .map(|l| {
            let mut row = toml::Table::new();
            row.insert("layout".into(), Value::String(l.trim().to_string()));
            row.insert(
                "variant".into(),
                Value::String(variants.next().unwrap_or_default().trim().to_string()),
            );
            Value::Table(row)
        })
        .collect();
    kb.insert("layouts".into(), Value::Array(rows));
}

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

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub idle: Idle,
    pub input: Input,
    #[serde(default)]
    pub output: Vec<RawOutput>,
    #[serde(default)]
    pub rule: Vec<RawRule>,
    pub bindings: BTreeMap<String, String>,
    pub autostart: Autostart,
    pub xwayland: Xwayland,
    pub night_light: NightLight,
    pub accessibility: Accessibility,
    pub privacy: Privacy,
    pub background: Background,
}

pub fn parse_clock(text: &str) -> Option<u32> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NightSchedule {
    #[default]
    Sun,
    Fixed,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NightLight {
    pub enable: bool,
    pub schedule: NightSchedule,
    pub latitude: f64,
    pub longitude: f64,
    pub start: String,
    pub end: String,
    pub temperature: u32,
    pub transition: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnScreenKeyboard {
    #[default]
    Off,
    Wvkbd,
    Squeekboard,
}

impl OnScreenKeyboard {
    pub fn program(self) -> Option<&'static str> {
        match self {
            OnScreenKeyboard::Off => None,
            OnScreenKeyboard::Wvkbd => Some("wvkbd-mobintl"),
            OnScreenKeyboard::Squeekboard => Some("squeekboard"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accessibility {
    pub screen_reader: bool,
    pub sticky_keys: bool,
    pub slow_keys_ms: u32,
    pub bounce_keys_ms: u32,
    pub on_screen_keyboard: OnScreenKeyboard,
    pub magnifier_step: f64,
    pub magnifier_max: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Fill,
    Fit,
    Center,
    Tile,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Background {
    pub image: String,
    pub fit: Fit,
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Privacy {
    pub location: bool,

    pub trusted_clients: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Autostart {
    pub commands: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Xwayland {
    pub enable: bool,

    pub follow: XFollow,
    pub scale: f64,
    pub app_scale: BTreeMap<String, f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XFollow {
    #[default]
    Primary,
    Sharpest,
    Fixed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VrrMode {
    #[default]
    Off,
    On,

    Fullscreen,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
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

    pub allow_tearing: bool,

    pub render_delay_ms: u32,

    pub snap_distance: f64,

    pub min_window_size: f64,

    pub edge_tile: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Idle {
    pub lock_after: u32,

    pub dpms_after: u32,

    pub suspend_after_battery: u32,

    pub suspend_after_ac: u32,

    pub lock_command: String,

    pub lock_before_sleep: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub method: InputMethod,
    pub keyboard: Keyboard,
    pub mouse: Mouse,
    pub touchpad: Touchpad,
    pub cursor: Cursor,
    pub gestures: Gestures,
    pub focus: FocusPolicy,
    pub super_tap: String,

    #[serde(default)]
    pub keyboard_device: Vec<KeyboardDevice>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMethod {
    #[default]
    None,
    Fcitx5,
}

impl InputMethod {
    pub fn program(self) -> Option<&'static str> {
        match self {
            InputMethod::None => None,
            InputMethod::Fcitx5 => Some("fcitx5"),
        }
    }

    pub fn environment(self) -> &'static [(&'static str, &'static str)] {
        match self {
            InputMethod::None => &[],
            InputMethod::Fcitx5 => &[("XMODIFIERS", "@im=fcitx"), ("QT_IM_MODULE", "fcitx")],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusPolicy {
    Click,
    #[default]
    Floating,
    Sloppy,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub theme: String,

    pub size: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub enum SwipeFingers {
    #[serde(rename = "0")]
    Off,
    #[default]
    #[serde(rename = "3")]
    Three,
    #[serde(rename = "4")]
    Four,
    #[serde(rename = "5")]
    Five,
}

impl SwipeFingers {
    pub fn count(self) -> Option<u32> {
        match self {
            SwipeFingers::Off => None,
            SwipeFingers::Three => Some(3),
            SwipeFingers::Four => Some(4),
            SwipeFingers::Five => Some(5),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gestures {
    pub tag_swipe_fingers: SwipeFingers,

    pub tag_swipe_super: bool,

    pub tag_swipe_distance: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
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

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyboard {
    pub rules: String,
    pub model: String,
    pub layouts: Vec<LayoutPair>,
    pub options: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutPair {
    pub layout: String,
    #[serde(default)]
    pub variant: String,
}

impl Keyboard {
    pub fn layout(&self) -> String {
        self.layouts
            .iter()
            .map(|p| p.layout.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn variant(&self) -> String {
        if self.layouts.iter().all(|p| p.variant.is_empty()) {
            return String::new();
        }
        self.layouts
            .iter()
            .map(|p| p.variant.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccelProfile {
    #[default]
    Adaptive,
    Flat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickMethod {
    #[default]
    Areas,
    Clickfinger,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mouse {
    pub natural_scroll: bool,
    pub accel_profile: AccelProfile,
    pub accel_speed: f64,
    pub scroll_speed: f64,
    pub middle_emulation: bool,
    pub left_handed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Touchpad {
    pub natural_scroll: bool,
    pub tap: bool,
    pub click_method: ClickMethod,
    pub disable_while_typing: bool,
    pub accel_profile: AccelProfile,
    pub accel_speed: f64,
    pub scroll_speed: f64,
    pub middle_emulation: bool,
    pub left_handed: bool,
}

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

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RawOutput {
    pub name: String,
    pub enable: String,
    pub mode: String,
    pub scale: f64,
    pub position: String,
    pub transform: OutputTransform,
    pub vrr: VrrMode,
    pub layout: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputConfig {
    pub name: String,
    pub enable: Option<bool>,
    pub mode: Option<String>,
    pub scale: Option<f64>,
    pub position: Option<(i32, i32)>,
    pub transform: Option<OutputTransform>,
    pub vrr: Option<VrrMode>,
    pub layout: Option<LayoutName>,
}

fn tri(v: &str) -> Option<bool> {
    match v {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn text(v: &str) -> Option<String> {
    Some(v.to_string()).filter(|s| !s.is_empty())
}

fn position_pair(s: &str) -> Result<Option<(i32, i32)>, String> {
    if s.is_empty() {
        return Ok(None);
    }
    let bad = || format!("position: expected X,Y, got {s:?}");
    let (x, y) = s.split_once(',').ok_or_else(bad)?;
    let x = x.trim().parse::<i32>().map_err(|_| bad())?;
    let y = y.trim().parse::<i32>().map_err(|_| bad())?;
    Ok(Some((x, y)))
}

impl RawOutput {
    fn typed(&self) -> Result<OutputConfig, String> {
        Ok(OutputConfig {
            name: self.name.clone(),
            enable: tri(&self.enable),
            mode: text(&self.mode),
            scale: Some(self.scale).filter(|s| *s != 0.0),
            position: position_pair(&self.position)?,
            transform: Some(self.transform),
            vrr: Some(self.vrr),
            layout: match self.layout.as_str() {
                "" | "inherit" => None,
                l => Some(
                    l.parse::<LayoutName>()
                        .map_err(|e| format!("layout: {e}"))?,
                ),
            },
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RawRule {
    pub app_id: String,
    pub title: String,
    pub tag: String,
    pub kind: String,
    pub transient: String,
    pub floating: String,
    pub tags: Vec<String>,
    pub output: String,
    pub width: f64,
    pub height: f64,
    pub position: String,
    pub fullscreen: String,
    pub no_focus: String,
    pub scratchpad: String,
    pub above: String,
    pub sticky: String,
    pub maximized: String,
    pub no_border: String,
    pub opacity: f64,
    pub remember: String,
    pub skip_switcher: String,
}

impl RawRule {
    fn typed(&self, workspaces: &[String]) -> Result<Rule, String> {
        let kind = match self.kind.as_str() {
            "normal" => Some(WindowKind::Normal),
            "dialog" => Some(WindowKind::Dialog),
            "utility" => Some(WindowKind::Utility),
            "popup" => Some(WindowKind::Popup),
            _ => None,
        };
        let position = match self.position.as_str() {
            "center" => Some(Position::Center),
            "under_pointer" => Some(Position::UnderPointer),
            "cascade" => Some(Position::Cascade),
            "smart" => Some(Position::Smart),
            _ => None,
        };
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err("opacity: expected 0 (unchanged) to 1".into());
        }
        let size = match (self.width > 0.0, self.height > 0.0) {
            (true, true) => Some((self.width, self.height)),
            (false, false) => None,
            _ => return Err("width and height go together".into()),
        };
        let mut bits = 0u32;
        for name in &self.tags {
            match workspaces.iter().position(|w| w == name) {
                Some(i) => {
                    bits |= u32::try_from(i)
                        .ok()
                        .and_then(|i| 1u32.checked_shl(i))
                        .unwrap_or(0)
                }
                None => return Err(format!("tags: no workspace named {name:?}")),
            }
        }
        Ok(Rule {
            matches: RuleMatch {
                app_id: text(&self.app_id).map(|s| Pattern::parse(&s)),
                title: text(&self.title).map(|s| Pattern::parse(&s)),
                tag: text(&self.tag).map(|s| Pattern::parse(&s)),
                kind,
                transient: tri(&self.transient),
            },
            actions: RuleActions {
                floating: tri(&self.floating),
                tags: Some(bits).filter(|t| *t != 0).map(Tags),
                output: text(&self.output),
                size,
                position,
                fullscreen: tri(&self.fullscreen),
                no_focus: tri(&self.no_focus),
                scratchpad: text(&self.scratchpad),
                above: tri(&self.above),
                sticky: tri(&self.sticky),
                maximized: tri(&self.maximized),
                no_border: tri(&self.no_border),
                opacity: Some(self.opacity as f32).filter(|o| *o > 0.0),
                remember: tri(&self.remember),
                skip_switcher: tri(&self.skip_switcher),
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModeSpec {
    pub width: u16,
    pub height: u16,

    pub refresh: Option<f64>,
}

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

#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub combo: KeyCombo,
    pub action: Action,
    pub text: String,
}

impl Binding {
    pub fn about(&self) -> String {
        self.action.about(&self.text)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Validated {
    pub raw: Config,
    pub bindings: Vec<Binding>,
    pub rules: Vec<Rule>,

    pub tag_layouts: Vec<LayoutMode>,
    pub outputs: Vec<(OutputConfig, Option<ModeSpec>)>,

    pub autostart: Vec<Vec<String>>,

    pub lock_command: Vec<String>,

    pub super_tap: Option<Action>,
}

impl Validated {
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

    pub fn output(&self, key: &str, name: &str) -> Option<&(OutputConfig, Option<ModeSpec>)> {
        self.outputs
            .iter()
            .find(|(o, _)| o.name == key)
            .or_else(|| self.outputs.iter().find(|(o, _)| o.name == name))
    }

    fn into_greeter(mut self, command: Vec<String>) -> Validated {
        self.bindings.clear();
        self.super_tap = None;
        self.rules.clear();
        self.autostart = vec![command];
        self.raw.general.gaps_inner = 0.0;
        self.raw.general.gaps_outer = 0.0;
        self.raw.general.border_width = 0.0;
        self.raw.xwayland.enable = false;
        self.raw.idle.lock_after = 0;
        self
    }

    #[allow(clippy::panic)]
    pub fn defaults() -> Validated {
        layered(&[])
            .map(|(v, _)| v)
            .unwrap_or_else(|e| panic!("built-in wm.toml is invalid: {}", e.join("; ")))
    }
}

impl Config {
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

        let cur = &self.input.cursor;
        if cur.theme.trim().is_empty() || cur.theme.contains('/') {
            errs.push(format!(
                "input.cursor.theme: not a theme name: {:?}",
                cur.theme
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
        let i = &self.idle;
        for (key, v) in [
            ("lock_after", i.lock_after),
            ("dpms_after", i.dpms_after),
            ("suspend_after_battery", i.suspend_after_battery),
            ("suspend_after_ac", i.suspend_after_ac),
        ] {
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
        for (key, v) in [
            ("night_light.start", &self.night_light.start),
            ("night_light.end", &self.night_light.end),
        ] {
            if parse_clock(v).is_none() {
                errs.push(format!("{key}: expected HH:MM, got {v:?}"));
            }
        }
        let a = &self.accessibility;
        if a.magnifier_max < a.magnifier_step {
            errs.push(format!(
                "accessibility.magnifier_max: must be at least the magnifier step ({}), got {}",
                a.magnifier_step, a.magnifier_max
            ));
        }
        let super_tap = match self.input.super_tap.parse::<Action>() {
            Ok(Action::None) => None,
            Ok(a) => Some(a),
            Err(e) => {
                errs.push(format!("input.super_tap: {e}"));
                None
            }
        };
        let mut lock_command = Vec::new();
        match crate::action::split_words(&i.lock_command) {
            Ok(v) if !v.is_empty() => lock_command = v,
            Ok(_) => errs.push("idle.lock_command: empty".into()),
            Err(e) => errs.push(format!("idle.lock_command: {e}")),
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
        for (i, raw) in self.output.iter().enumerate() {
            if raw.name.is_empty() {
                errs.push(format!("output[{i}].name: empty"));
            }
            if self.output.iter().take(i).any(|p| p.name == raw.name) {
                errs.push(format!("output[{i}].name: {:?} configured twice", raw.name));
            }
            let o = match raw.typed() {
                Ok(o) => o,
                Err(e) => {
                    errs.push(format!("output[{i}].{e}"));
                    continue;
                }
            };
            match o.mode.as_deref().map(parse_mode).transpose() {
                Ok(m) => outputs.push((o, m.flatten())),
                Err(e) => errs.push(format!("output[{i}].{e}")),
            }
        }

        let mut rules = Vec::new();
        for (i, r) in self.rule.iter().enumerate() {
            match r.typed(&g.tags) {
                Ok(r) => rules.push(r),
                Err(e) => errs.push(format!("rule[{i}]: {e}")),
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
                bindings.push(Binding {
                    combo,
                    action,
                    text: v.trim().to_string(),
                });
            }
        }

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
                rules,
                tag_layouts,
                outputs,
                autostart,
                lock_command,
                super_tap,
            })
        } else {
            Err(errs)
        }
    }
}

fn schema() -> Result<Schema, Vec<String>> {
    Schema::parse(SCHEMA).map_err(|e| e.0.iter().map(ToString::to_string).collect())
}

pub fn defaults_text() -> anyhow::Result<String> {
    match schema() {
        Ok(s) => Ok(s.render_defaults()),
        Err(e) => rot_core::diagnosed!("{}", e.join("\n")),
    }
}

fn layered(layers: &[(Option<&Path>, &str)]) -> Result<(Validated, Vec<String>), Vec<String>> {
    let loaded: rot_core::config::Loaded<Config> =
        component_from_layers(&schema()?, MIGRATIONS, layers);
    let v = loaded.value.validate()?;
    Ok((v, loaded.problems.iter().map(ToString::to_string).collect()))
}

fn keymaps(v: &Validated) -> Result<(), Vec<String>> {
    check_keymap(&v.raw.input.keyboard)?;
    for d in &v.raw.input.keyboard_device {
        check_keymap(&d.as_keyboard(&v.raw.input.keyboard))?;
    }
    Ok(())
}

enum Step {
    Key(String),
    Index(usize),
}

fn flush(key: &mut String, out: &mut Vec<Step>) {
    if !key.is_empty() {
        out.push(Step::Key(std::mem::take(key)));
    }
}

fn steps(problem: &str) -> Vec<Step> {
    let mut out = Vec::new();
    let mut key = String::new();
    let mut chars = problem.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => key.extend(chars.by_ref().take_while(|&c| c != '"')),
            '.' => flush(&mut key, &mut out),
            '[' => {
                flush(&mut key, &mut out);
                match chars
                    .by_ref()
                    .take_while(|&c| c != ']')
                    .collect::<String>()
                    .parse()
                {
                    Ok(i) => out.push(Step::Index(i)),
                    Err(_) => return out,
                }
            }
            ':' | ' ' => break,
            c => key.push(c),
        }
    }
    flush(&mut key, &mut out);
    out
}

fn child<'a>(v: &'a mut toml::Value, step: &Step) -> Option<&'a mut toml::Value> {
    match (v, step) {
        (toml::Value::Table(t), Step::Key(k)) => t.get_mut(k),
        (toml::Value::Array(a), Step::Index(i)) => a.get_mut(*i),
        _ => None,
    }
}

fn remove(mut v: &mut toml::Value, path: &[Step]) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    for step in parents {
        match child(v, step) {
            Some(c) => v = c,
            None => return false,
        }
    }
    match (v, last) {
        (toml::Value::Table(t), Step::Key(k)) => t.remove(k).is_some(),
        (toml::Value::Array(a), Step::Index(i)) if *i < a.len() => {
            a.remove(*i);
            true
        }
        _ => false,
    }
}

fn drop_key(layers: &mut [(&Path, toml::Value)], problem: &str) -> bool {
    let path = steps(problem);
    (1..=path.len()).rev().any(|n| {
        let prefix = path.get(..n).unwrap_or_default();
        layers
            .iter_mut()
            .fold(false, |hit, (_, v)| remove(v, prefix) | hit)
    })
}

const REPAIRS: usize = 32;

#[derive(Clone, Debug)]
pub struct Paths {
    pub machine: PathBuf,
    pub user: Option<PathBuf>,
    pub greeter: Option<Vec<String>>,
}

impl Paths {
    pub fn standard(user_override: Option<PathBuf>) -> Paths {
        let user = user_override.or_else(|| {
            rot_sys::fsutil::xdg_config_home()
                .ok()
                .map(|d| d.join("rot/wm.toml"))
        });
        Paths {
            machine: PathBuf::from("/etc/rot/wm.toml"),
            user,
            greeter: None,
        }
    }

    pub fn greeter(command: Vec<String>) -> Paths {
        Paths {
            machine: PathBuf::from("/etc/rot/greeter-wm.toml"),
            user: None,
            greeter: Some(command),
        }
    }

    pub fn load(&self) -> (Option<Validated>, Vec<String>) {
        let mut problems = Vec::new();
        let mut layers: Vec<(&Path, toml::Value)> = Vec::new();
        for p in std::iter::once(&self.machine).chain(self.user.as_ref()) {
            match rot_sys::fsutil::read_opt(p) {
                Ok(None) => {}
                Ok(Some(text)) => match text.parse::<toml::Table>() {
                    Ok(t) => layers.push((p, toml::Value::Table(t))),
                    Err(e) => problems.push(format!(
                        "{}: not valid TOML, the whole file is ignored: {}",
                        p.display(),
                        e.message()
                    )),
                },
                Err(e) => problems.push(format!("{}: {e:#}", p.display())),
            }
        }
        for _ in 0..REPAIRS {
            let texts: Vec<(&Path, String)> = layers
                .iter()
                .map(|(p, v)| (*p, toml::to_string(v).unwrap_or_default()))
                .collect();
            let refs: Vec<(Option<&Path>, &str)> =
                texts.iter().map(|(p, t)| (Some(*p), t.as_str())).collect();
            let errs = match layered(&refs)
                .and_then(|(v, warnings)| keymaps(&v).map(|()| (v, warnings)))
            {
                Ok((v, warnings)) => {
                    problems.extend(warnings);
                    return (Some(self.finish(v)), problems);
                }
                Err(errs) => errs,
            };
            let repaired = errs
                .iter()
                .fold(false, |any, e| drop_key(&mut layers, e) | any);
            problems.extend(errs.into_iter().map(|e| format!("{e} (ignored)")));
            if !repaired {
                break;
            }
        }
        (None, problems)
    }

    pub fn defaults(&self) -> Validated {
        self.finish(Validated::defaults())
    }

    fn finish(&self, v: Validated) -> Validated {
        match &self.greeter {
            Some(command) => v.into_greeter(command.clone()),
            None => v,
        }
    }
}

pub fn validate_layers(layers: &[(Option<&Path>, &str)]) -> Result<Validated, Vec<String>> {
    let (v, problems) = layered(layers)?;
    if !problems.is_empty() {
        return Err(problems);
    }
    keymaps(&v)?;
    Ok(v)
}

pub fn validate_config_text(text: &str) -> Result<(), Vec<String>> {
    validate_layers(&[(None, text)]).map(|_| ())
}

impl KeyboardDevice {
    pub fn as_keyboard(&self, base: &Keyboard) -> Keyboard {
        Keyboard {
            rules: base.rules.clone(),
            model: self.model.clone(),
            layouts: {
                let mut variants = self.variant.split(',');
                self.layout
                    .split(',')
                    .map(|l| LayoutPair {
                        layout: l.trim().to_string(),
                        variant: variants.next().unwrap_or_default().trim().to_string(),
                    })
                    .collect()
            },
            options: self.options.clone(),
            ..base.clone()
        }
    }
}

impl Validated {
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

pub fn check_keymap(kb: &Keyboard) -> Result<(), Vec<String>> {
    use xkbcommon::xkb;
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let opts = (!kb.options.is_empty()).then(|| kb.options.clone());
    match xkb::Keymap::new_from_names(
        &ctx,
        &kb.rules,
        &kb.model,
        &kb.layout(),
        &kb.variant(),
        opts,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    ) {
        Some(_) => Ok(()),
        None => Err(vec![format!(
            "input.keyboard: xkb could not compile layout {:?} variant {:?} options {:?}",
            kb.layout(),
            kb.variant(),
            kb.options
        )]),
    }
}
