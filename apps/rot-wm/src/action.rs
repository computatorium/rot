use std::fmt;
use std::str::FromStr;

use rot_core::chord::{Chord, ChordKey};
use rot_layout::{ContainerKind, Dir, Layout, LayoutMode, Orient, Side, Snap, WindowId};
use xkbcommon::xkb::{self, Keysym};

pub const MAX_TAGS: u8 = 32;

rot_base::named! {
    pub enum Capture {
        Region = "region",
        Window = "window",
        Output = "output",
        All = "all",
        Record = "record",
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutName(pub LayoutMode);

impl LayoutName {
    pub const NAMES: &'static [&'static str] = &[
        "tile",
        "tile_right",
        "tile_top",
        "tile_bottom",
        "centered_master",
        "grid",
        "columns",
        "rows",
        "monocle",
        "dwindle",
        "spiral",
        "deck",
        "tree",
    ];

    pub fn name(self) -> &'static str {
        match self.0 {
            LayoutMode::Tree => "tree",
            LayoutMode::Auto(l) => match l {
                Layout::MasterStack { side: Side::Left } => "tile",
                Layout::MasterStack { side: Side::Right } => "tile_right",
                Layout::MasterStack { side: Side::Top } => "tile_top",
                Layout::MasterStack { side: Side::Bottom } => "tile_bottom",
                Layout::CenteredMaster => "centered_master",
                Layout::Grid => "grid",
                Layout::Columns => "columns",
                Layout::Rows => "rows",
                Layout::Monocle => "monocle",
                Layout::Dwindle => "dwindle",
                Layout::Spiral => "spiral",
                Layout::Deck => "deck",
            },
        }
    }
}

impl Default for LayoutName {
    fn default() -> Self {
        LayoutName(LayoutMode::Auto(Layout::MasterStack { side: Side::Left }))
    }
}

impl FromStr for LayoutName {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let auto = |l| Ok(LayoutName(LayoutMode::Auto(l)));
        match s {
            "tile" | "master_stack" => auto(Layout::MasterStack { side: Side::Left }),
            "tile_right" => auto(Layout::MasterStack { side: Side::Right }),
            "tile_top" => auto(Layout::MasterStack { side: Side::Top }),
            "tile_bottom" => auto(Layout::MasterStack { side: Side::Bottom }),
            "centered_master" => auto(Layout::CenteredMaster),
            "grid" => auto(Layout::Grid),
            "columns" => auto(Layout::Columns),
            "rows" => auto(Layout::Rows),
            "monocle" => auto(Layout::Monocle),
            "dwindle" => auto(Layout::Dwindle),
            "spiral" => auto(Layout::Spiral),
            "deck" => auto(Layout::Deck),
            "tree" => Ok(LayoutName(LayoutMode::Tree)),
            _ => Err(format!(
                "unknown layout {s:?} (expected one of: {})",
                Self::NAMES.join(", ")
            )),
        }
    }
}

impl<'de> serde::Deserialize<'de> for LayoutName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OutputTarget {
    Next,
    Prev,
    Named(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutStep {
    Next,
    Prev,
    Index(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Magnify {
    In,
    Out,
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Spawn(Vec<String>),

    Window(WindowId, Box<Action>),

    WindowMenu,

    Switcher(bool),

    Grab(bool),

    Pip(Option<bool>),

    KeyboardLayout(LayoutStep),

    Osk(Option<bool>),

    Close,

    View(u8),

    ToggleView(u8),

    ViewPrevious,

    ViewRelative(i8),

    Dpms(Option<bool>),

    Lock,

    Capture(Capture),

    Magnify(Magnify),

    MoveToTag(u8),

    ToggleTag(u8),

    FocusNext,
    FocusPrev,

    FocusDir(Dir),

    MoveDir(Dir),

    SwapMaster,

    MasterRatio(f64),

    IncMaster(i32),

    CycleLayout,

    SetLayout(LayoutName),

    Split(Orient),

    Container(ContainerKind),
    ToggleFloating,
    ToggleFullscreen,
    ToggleSticky,
    ToggleMaximized,
    ToggleAbove,
    Minimize,
    Restore,
    ShowDesktop,
    Snap(Snap),
    MoveBy(f64, f64),
    ResizeBy(f64, f64),
    Opacity(f32),
    FocusRecent,
    FocusWindow(u64),
    MoveWorkspaceToOutput(OutputTarget),

    ScratchpadToggle(String),

    ScratchpadMove(String),

    Mark(String),

    FocusMark(String),
    FocusOutput(OutputTarget),
    MoveToOutput(OutputTarget),

    Reload,

    Exit,

    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ArgKind {
    None,
    Command,
    Name,
    WindowId,
    Choice(&'static [&'static str]),
    Output,
    Tag,
    Step,
    Delta,
    Pair,
}

const ON_OFF: &[&str] = &["on", "off", "toggle"];
const DIRECTIONS: &[&str] = &["left", "right", "up", "down"];

impl Action {
    pub fn arg_kind(verb: &str) -> ArgKind {
        match verb {
            "spawn" => ArgKind::Command,
            "scratchpad_toggle" | "scratchpad_move" | "mark" | "focus_mark" | "window" => {
                ArgKind::Name
            }
            "focus_window" => ArgKind::WindowId,
            "switcher" => ArgKind::Choice(&["next", "prev"]),
            "grab" => ArgKind::Choice(&["move", "resize"]),
            "pip" | "osk" | "dpms" => ArgKind::Choice(ON_OFF),
            "capture" => ArgKind::Choice(Capture::NAMES),
            "keyboard_layout" => ArgKind::Choice(&["next", "prev"]),
            "magnify" => ArgKind::Choice(&["in", "out", "reset"]),
            "focus" => ArgKind::Choice(&["next", "prev", "left", "right", "up", "down"]),
            "move" => ArgKind::Choice(DIRECTIONS),
            "split" => ArgKind::Choice(&["h", "v"]),
            "container" => ArgKind::Choice(&["split_h", "split_v", "tabbed", "stacked"]),
            "layout" => ArgKind::Choice(LayoutName::NAMES),
            "snap" => ArgKind::Choice(Snap::NAMES),
            "view" | "toggle_view" | "move_to_tag" | "toggle_tag" => ArgKind::Tag,
            "view_relative" | "inc_master" => ArgKind::Step,
            "master_ratio" | "opacity" => ArgKind::Delta,
            "move_by" | "resize_by" => ArgKind::Pair,
            "move_workspace_to_output" | "focus_output" | "move_to_output" => ArgKind::Output,
            _ => ArgKind::None,
        }
    }

    pub const VERBS: &'static [&'static str] = &[
        "spawn",
        "window",
        "window_menu",
        "switcher",
        "grab",
        "pip",
        "keyboard_layout",
        "osk",
        "close",
        "view",
        "toggle_view",
        "view_previous",
        "view_relative",
        "dpms",
        "lock",
        "capture",
        "magnify",
        "move_to_tag",
        "toggle_tag",
        "focus",
        "move",
        "swap_master",
        "master_ratio",
        "inc_master",
        "cycle_layout",
        "layout",
        "split",
        "container",
        "toggle_floating",
        "toggle_fullscreen",
        "toggle_sticky",
        "maximize",
        "toggle_above",
        "minimize",
        "restore",
        "show_desktop",
        "snap",
        "move_by",
        "resize_by",
        "opacity",
        "focus_recent",
        "focus_window",
        "move_workspace_to_output",
        "scratchpad_toggle",
        "scratchpad_move",
        "mark",
        "focus_mark",
        "focus_output",
        "move_to_output",
        "reload",
        "exit",
        "none",
    ];
}

fn parse_tag(verb: &str, arg: Option<&str>) -> Result<u8, String> {
    let a = arg.ok_or_else(|| format!("{verb}: missing tag number (1..={MAX_TAGS})"))?;
    match a.parse::<u8>() {
        Ok(n) if (1..=MAX_TAGS).contains(&n) => Ok(n - 1),
        _ => Err(format!("{verb}: tag must be 1..={MAX_TAGS}, got {a:?}")),
    }
}

fn parse_dir(verb: &str, arg: Option<&str>) -> Result<Dir, String> {
    match arg {
        Some("left") => Ok(Dir::Left),
        Some("right") => Ok(Dir::Right),
        Some("up") => Ok(Dir::Up),
        Some("down") => Ok(Dir::Down),
        Some(a) => Err(format!(
            "{verb}: expected left, right, up or down, got {a:?}"
        )),
        None => Err(format!("{verb}: missing direction")),
    }
}

fn parse_output(verb: &str, arg: Option<&str>) -> Result<OutputTarget, String> {
    match arg {
        Some("next") => Ok(OutputTarget::Next),
        Some("prev") => Ok(OutputTarget::Prev),
        Some(name) => Ok(OutputTarget::Named(name.to_owned())),
        None => Err(format!("{verb}: missing output (next, prev or a name)")),
    }
}

fn pair(verb: &str, words: &[&str]) -> Result<(f64, f64), String> {
    let bad = || format!("{verb}: expected two numbers, for example 32 0");
    match words {
        [a, b] => {
            let x = a.parse::<f64>().map_err(|_| bad())?;
            let y = b.parse::<f64>().map_err(|_| bad())?;
            if x.is_finite() && y.is_finite() {
                Ok((x, y))
            } else {
                Err(bad())
            }
        }
        _ => Err(bad()),
    }
}

fn name_arg(verb: &str, arg: Option<&str>) -> Result<String, String> {
    arg.map(str::to_owned)
        .ok_or_else(|| format!("{verb}: missing name"))
}

pub fn split_words(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err("unterminated single quote".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => cur.push(c),
                            Some(c) => {
                                cur.push('\\');
                                cur.push(c);
                            }
                            None => return Err("unterminated double quote".into()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err("unterminated double quote".into()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                match chars.next() {
                    Some(c) => cur.push(c),
                    None => return Err("trailing backslash".into()),
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

impl FromStr for Action {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (verb, rest) = match s.split_once(char::is_whitespace) {
            Some((v, r)) => (v, r.trim()),
            None => (s, ""),
        };
        let words: Vec<&str> = rest.split_whitespace().collect();
        let arg = words.first().copied();
        let no_args = |a: Action| {
            if words.is_empty() {
                Ok(a)
            } else {
                Err(format!("{verb}: takes no arguments, got {rest:?}"))
            }
        };
        let one_arg = |r: Result<Action, String>| {
            if words.len() > 1 {
                Err(format!("{verb}: takes one argument, got {rest:?}"))
            } else {
                r
            }
        };
        match verb {
            "spawn" => {
                let argv = split_words(rest).map_err(|e| format!("spawn: {e}"))?;
                if argv.is_empty() {
                    return Err("spawn: missing program".into());
                }
                Ok(Action::Spawn(argv))
            }
            "window" => {
                let (id, inner) = rest
                    .split_once(char::is_whitespace)
                    .ok_or("window: expected a window id and an action")?;
                let id = id
                    .parse::<u64>()
                    .map_err(|_| format!("window: {id:?} is not a window id"))?;
                inner
                    .parse::<Action>()
                    .map(|a| Action::Window(WindowId(id), Box::new(a)))
            }
            "window_menu" => no_args(Action::WindowMenu),
            "switcher" => one_arg(match arg {
                Some("next") => Ok(Action::Switcher(true)),
                Some("prev") => Ok(Action::Switcher(false)),
                _ => Err("switcher: expected next or prev".into()),
            }),
            "grab" => one_arg(match arg {
                Some("move") => Ok(Action::Grab(false)),
                Some("resize") => Ok(Action::Grab(true)),
                _ => Err("grab: expected move or resize".into()),
            }),
            "pip" => one_arg(match arg {
                None | Some("toggle") => Ok(Action::Pip(None)),
                Some("on") => Ok(Action::Pip(Some(true))),
                Some("off") => Ok(Action::Pip(Some(false))),
                _ => Err("pip: expected on, off or toggle".into()),
            }),
            "keyboard_layout" => one_arg(match arg {
                Some("next") => Ok(Action::KeyboardLayout(LayoutStep::Next)),
                Some("prev") => Ok(Action::KeyboardLayout(LayoutStep::Prev)),
                Some(n) => n
                    .parse::<u32>()
                    .map(|i| Action::KeyboardLayout(LayoutStep::Index(i)))
                    .map_err(|_| "keyboard_layout: expected next, prev or an index".into()),
                None => Err("keyboard_layout: expected next, prev or an index".into()),
            }),
            "osk" => one_arg(match arg {
                None | Some("toggle") => Ok(Action::Osk(None)),
                Some("on") => Ok(Action::Osk(Some(true))),
                Some("off") => Ok(Action::Osk(Some(false))),
                _ => Err("osk: expected on, off or toggle".into()),
            }),
            "close" => no_args(Action::Close),
            "view" => one_arg(parse_tag(verb, arg).map(Action::View)),
            "toggle_view" => one_arg(parse_tag(verb, arg).map(Action::ToggleView)),
            "view_previous" => no_args(Action::ViewPrevious),
            "view_relative" => {
                one_arg(match arg.map(|a| a.trim_start_matches('+').parse::<i8>()) {
                    Some(Ok(n)) if n != 0 => Ok(Action::ViewRelative(n)),
                    _ => Err(format!("{verb}: expected a non-zero step like +1 or -1")),
                })
            }
            "dpms" => one_arg(match arg {
                Some("on") => Ok(Action::Dpms(Some(true))),
                Some("off") => Ok(Action::Dpms(Some(false))),
                Some("toggle") => Ok(Action::Dpms(None)),
                _ => Err(format!("{verb}: expected on, off or toggle")),
            }),
            "lock" => no_args(Action::Lock),
            "capture" => one_arg(match arg.and_then(Capture::parse) {
                Some(c) => Ok(Action::Capture(c)),
                None => Err(format!(
                    "{verb}: expected region, window, output, all or record"
                )),
            }),
            "magnify" => one_arg(match arg {
                Some("in") => Ok(Action::Magnify(Magnify::In)),
                Some("out") => Ok(Action::Magnify(Magnify::Out)),
                Some("reset") => Ok(Action::Magnify(Magnify::Reset)),
                _ => Err(format!("{verb}: expected in, out or reset")),
            }),
            "move_to_tag" => one_arg(parse_tag(verb, arg).map(Action::MoveToTag)),
            "toggle_tag" => one_arg(parse_tag(verb, arg).map(Action::ToggleTag)),
            "focus" => one_arg(match arg {
                Some("next") => Ok(Action::FocusNext),
                Some("prev") => Ok(Action::FocusPrev),
                _ => parse_dir(verb, arg)
                    .map(Action::FocusDir)
                    .map_err(|_| "focus: expected next, prev, left, right, up or down".into()),
            }),
            "move" => one_arg(parse_dir(verb, arg).map(Action::MoveDir)),
            "swap_master" => no_args(Action::SwapMaster),
            "master_ratio" => one_arg(match arg.map(|a| a.parse::<f64>()) {
                Some(Ok(d)) if d.is_finite() && d.abs() <= 1.0 => Ok(Action::MasterRatio(d)),
                _ => Err(format!(
                    "master_ratio: expected a delta like +0.05 or -0.05, got {rest:?}"
                )),
            }),
            "inc_master" => one_arg(match arg.map(|a| a.parse::<i32>()) {
                Some(Ok(d)) if d.abs() <= 32 => Ok(Action::IncMaster(d)),
                _ => Err(format!(
                    "inc_master: expected a delta like 1 or -1, got {rest:?}"
                )),
            }),
            "cycle_layout" => no_args(Action::CycleLayout),
            "split" => one_arg(match arg {
                Some("h" | "horizontal") => Ok(Action::Split(Orient::H)),
                Some("v" | "vertical") => Ok(Action::Split(Orient::V)),
                _ => Err("split: expected h or v".into()),
            }),
            "container" => one_arg(match arg {
                Some("split_h") => Ok(Action::Container(ContainerKind::Split(Orient::H))),
                Some("split_v") => Ok(Action::Container(ContainerKind::Split(Orient::V))),
                Some("tabbed") => Ok(Action::Container(ContainerKind::Tabbed)),
                Some("stacked") => Ok(Action::Container(ContainerKind::Stacked)),
                _ => Err("container: expected split_h, split_v, tabbed or stacked".into()),
            }),
            "layout" => one_arg(match arg {
                Some(a) => a
                    .parse::<LayoutName>()
                    .map(Action::SetLayout)
                    .map_err(|e| format!("layout: {e}")),
                None => Err("layout: missing layout name".into()),
            }),
            "toggle_floating" => no_args(Action::ToggleFloating),
            "toggle_fullscreen" => no_args(Action::ToggleFullscreen),
            "toggle_sticky" => no_args(Action::ToggleSticky),
            "maximize" => no_args(Action::ToggleMaximized),
            "toggle_above" => no_args(Action::ToggleAbove),
            "minimize" => no_args(Action::Minimize),
            "restore" => no_args(Action::Restore),
            "show_desktop" => no_args(Action::ShowDesktop),
            "focus_recent" => no_args(Action::FocusRecent),
            "focus_window" => one_arg(match arg.map(str::parse::<u64>) {
                Some(Ok(id)) => Ok(Action::FocusWindow(id)),
                _ => Err(format!("focus_window: expected a window id, got {rest:?}")),
            }),
            "snap" => one_arg(match arg.and_then(Snap::parse) {
                Some(r) => Ok(Action::Snap(r)),
                None => Err(format!("snap: expected one of: {}", Snap::NAMES.join(", "))),
            }),
            "move_by" => pair(verb, &words).map(|(x, y)| Action::MoveBy(x, y)),
            "resize_by" => pair(verb, &words).map(|(x, y)| Action::ResizeBy(x, y)),
            "opacity" => one_arg(match arg.map(|a| a.parse::<f32>()) {
                Some(Ok(d)) if d.is_finite() && d.abs() <= 1.0 => Ok(Action::Opacity(d)),
                _ => Err(format!(
                    "opacity: expected a delta like +0.1 or -0.1, got {rest:?}"
                )),
            }),
            "move_workspace_to_output" => {
                one_arg(parse_output(verb, arg).map(Action::MoveWorkspaceToOutput))
            }
            "scratchpad_toggle" => one_arg(name_arg(verb, arg).map(Action::ScratchpadToggle)),
            "scratchpad_move" => one_arg(name_arg(verb, arg).map(Action::ScratchpadMove)),
            "mark" => one_arg(name_arg(verb, arg).map(Action::Mark)),
            "focus_mark" => one_arg(name_arg(verb, arg).map(Action::FocusMark)),
            "focus_output" => one_arg(parse_output(verb, arg).map(Action::FocusOutput)),
            "move_to_output" => one_arg(parse_output(verb, arg).map(Action::MoveToOutput)),
            "reload" => no_args(Action::Reload),
            "exit" => no_args(Action::Exit),
            "none" => no_args(Action::None),
            "" => Err("empty action".into()),
            _ => Err(format!(
                "unknown action {verb:?} (expected one of: {})",
                Action::VERBS.join(", ")
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub logo: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub mods: Mods,
    pub sym: Keysym,
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.mods;
        for (on, name) in [
            (m.logo, "Super"),
            (m.ctrl, "Ctrl"),
            (m.alt, "Alt"),
            (m.shift, "Shift"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", xkb::keysym_get_name(self.sym))
    }
}

const NAMED_KEYS: &[(ChordKey, &str)] = &[
    (ChordKey::Escape, "Escape"),
    (ChordKey::Enter, "Return"),
    (ChordKey::Tab, "Tab"),
    (ChordKey::Backspace, "BackSpace"),
    (ChordKey::Delete, "Delete"),
    (ChordKey::Insert, "Insert"),
    (ChordKey::Left, "Left"),
    (ChordKey::Right, "Right"),
    (ChordKey::Up, "Up"),
    (ChordKey::Down, "Down"),
    (ChordKey::Home, "Home"),
    (ChordKey::End, "End"),
    (ChordKey::PageUp, "Prior"),
    (ChordKey::PageDown, "Next"),
    (ChordKey::Space, "space"),
    (ChordKey::Menu, "Menu"),
];

impl KeyCombo {
    pub fn from_chord(c: &Chord) -> Option<KeyCombo> {
        let sym = match c.key {
            ChordKey::F(n) => xkb::keysym_from_name(&format!("F{n}"), xkb::KEYSYM_NO_FLAGS),
            ChordKey::Char(ch) => Keysym::from_char(ch),
            k => {
                let name = NAMED_KEYS.iter().find(|(x, _)| *x == k)?.1;
                xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS)
            }
        };
        (sym.raw() != 0).then(|| KeyCombo {
            mods: Mods {
                logo: c.logo,
                ctrl: c.ctrl,
                alt: c.alt,
                shift: c.shift,
            },
            sym: normalize(sym),
        })
    }

    pub fn shown(&self) -> String {
        self.to_chord()
            .map_or_else(|| self.to_string(), |c| c.to_string())
    }

    pub fn to_chord(&self) -> Option<Chord> {
        let name = xkb::keysym_get_name(self.sym);
        let key = NAMED_KEYS
            .iter()
            .find(|(_, n)| n.eq_ignore_ascii_case(&name))
            .map(|(k, _)| *k)
            .or_else(|| {
                name.strip_prefix('F')
                    .and_then(|n| n.parse::<u8>().ok())
                    .filter(|n| (1..=24).contains(n))
                    .map(ChordKey::F)
            })
            .or_else(|| self.sym.key_char().map(ChordKey::Char))?;
        Some(Chord {
            ctrl: self.mods.ctrl,
            alt: self.mods.alt,
            shift: self.mods.shift,
            logo: self.mods.logo,
            key,
        })
    }
}

pub fn normalize(sym: Keysym) -> Keysym {
    match sym.key_char() {
        Some(c) if c.is_uppercase() => {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) => Keysym::from_char(l),
                _ => sym,
            }
        }
        _ => sym,
    }
}

impl FromStr for KeyCombo {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let Some((key, mods)) = parts.split_last() else {
            return Err("empty key combination".into());
        };

        if key.is_empty() {
            return Err(format!(
                "{s:?}: missing key after the last '+' (write `plus` for the + key)"
            ));
        }
        let mut m = Mods::default();
        for &p in mods {
            let slot = match p.to_ascii_lowercase().as_str() {
                "super" | "logo" | "mod4" | "win" => &mut m.logo,
                "ctrl" | "control" => &mut m.ctrl,
                "alt" | "mod1" => &mut m.alt,
                "shift" => &mut m.shift,
                _ => {
                    return Err(format!(
                        "{s:?}: unknown modifier {p:?} (expected Super, Ctrl, Alt or Shift)"
                    ));
                }
            };
            if *slot {
                return Err(format!("{s:?}: modifier {p:?} given twice"));
            }
            *slot = true;
        }
        let sym = xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE);
        if sym.raw() == 0 {
            return Err(format!(
                "{s:?}: unknown key {key:?} (use an xkb keysym name)"
            ));
        }
        Ok(KeyCombo {
            mods: m,
            sym: normalize(sym),
        })
    }
}

impl Action {
    fn template(&self) -> &'static str {
        match self {
            Action::Spawn(_) => "Run {}",
            Action::Window(_, inner) => inner.template(),
            Action::WindowMenu => "Window menu",
            Action::Switcher(_) => "Switch windows ({})",
            Action::Grab(_) => "Grab the window to {}",
            Action::Pip(_) => "Picture in picture ({})",
            Action::KeyboardLayout(_) => "Keyboard layout: {}",
            Action::Osk(_) => "On-screen keyboard ({})",
            Action::Close => "Close the window",
            Action::View(_) => "Show workspace {}",
            Action::ToggleView(_) => "Show or hide workspace {} beside the current one",
            Action::ViewPrevious => "Back to the previous workspace",
            Action::ViewRelative(_) => "Workspace {}",
            Action::Dpms(_) => "Screens power ({})",
            Action::Lock => "Lock the screen",
            Action::Capture(_) => "Screenshot: {}",
            Action::Magnify(_) => "Magnifier: {}",
            Action::MoveToTag(_) => "Move the window to workspace {}",
            Action::ToggleTag(_) => "Also show the window on workspace {}",
            Action::FocusNext | Action::FocusPrev | Action::FocusDir(_) => "Focus {}",
            Action::MoveDir(_) => "Move the window {}",
            Action::SwapMaster => "Swap with the main window",
            Action::MasterRatio(_) => "Main area size {}",
            Action::IncMaster(_) => "Main windows {}",
            Action::CycleLayout => "Next layout",
            Action::SetLayout(_) => "Layout: {}",
            Action::Split(_) => "Split {}",
            Action::Container(_) => "Container: {}",
            Action::ToggleFloating => "Float or tile the window",
            Action::ToggleFullscreen => "Fullscreen",
            Action::ToggleSticky => "Show the window on every workspace",
            Action::ToggleMaximized => "Maximize or restore",
            Action::ToggleAbove => "Keep the window on top",
            Action::Minimize => "Minimize",
            Action::Restore => "Restore minimized windows",
            Action::ShowDesktop => "Show the desktop",
            Action::Snap(_) => "Snap the window: {}",
            Action::MoveBy(..) => "Move the window by {}",
            Action::ResizeBy(..) => "Resize the window by {}",
            Action::Opacity(_) => "Window opacity {}",
            Action::FocusRecent => "Focus the previous window",
            Action::FocusWindow(_) => "Focus window {}",
            Action::MoveWorkspaceToOutput(_) => "Move the workspace to the {} screen",
            Action::ScratchpadToggle(_) => "Show or hide scratchpad {}",
            Action::ScratchpadMove(_) => "Move the window to scratchpad {}",
            Action::Mark(_) => "Mark the window {}",
            Action::FocusMark(_) => "Focus the window marked {}",
            Action::FocusOutput(_) => "Focus the {} screen",
            Action::MoveToOutput(_) => "Move the window to the {} screen",
            Action::Reload => "Reload the configuration",
            Action::Exit => "Leave the session",
            Action::None => "Nothing",
        }
    }

    pub fn about(&self, text: &str) -> String {
        let text = text.trim();
        let rest = text
            .split_once(char::is_whitespace)
            .map_or("", |(_, r)| r.trim());
        if let Action::Spawn(_) = self
            && let Some(verb) = rest.strip_prefix("rot-shell msg ")
        {
            return format!("Panel: {verb}");
        }
        self.template().replace("{}", rest)
    }
}
