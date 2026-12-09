//! Actions and key combinations.
//!
//! Bindings (`[bindings]` in `wm.toml`) and the IPC `action` request share
//! one vocabulary: an action string such as `view 3` or `spawn foot -e htop`
//! parses into a typed [`Action`]. Parsing is strict; errors name the
//! offending word so a broken config points at its own mistake.

use std::fmt;
use std::str::FromStr;

use rot_layout::{ContainerKind, Dir, Layout, LayoutMode, Orient, Side};
use xkbcommon::xkb::{self, Keysym};

/// Highest tag number accepted in actions (rot-layout supports 32 tags).
pub const MAX_TAGS: u8 = 32;

/// A layout as named in configuration and actions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutName(pub LayoutMode);

impl LayoutName {
    /// Every accepted name, for error messages and docs.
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

    /// The canonical name.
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

/// Which output an output-directed action means.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputTarget {
    Next,
    Prev,
    Named(String),
}

/// Something the compositor can do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Run a program (argument vector; never a shell).
    Spawn(Vec<String>),
    /// Ask the focused window to close.
    Close,
    /// Show exactly this tag (0-based) on the focused output.
    View(u8),
    /// Toggle a tag's visibility on the focused output.
    ToggleView(u8),
    /// Go back to the previously shown tags.
    ViewPrevious,
    /// Show the tag `n` steps after (negative: before) the primary one,
    /// wrapping around.
    ViewRelative(i8),
    /// Output power: Some(on) or None = toggle.
    Dpms(Option<bool>),
    /// Move the focused window to exactly this tag.
    MoveToTag(u8),
    /// Toggle a tag on the focused window.
    ToggleTag(u8),
    /// Focus the next/previous window in tiling order.
    FocusNext,
    FocusPrev,
    /// Focus the nearest window in a direction.
    FocusDir(Dir),
    /// Move the focused tiled window in a direction.
    MoveDir(Dir),
    /// dwm zoom: swap the focused window with the master.
    SwapMaster,
    /// Add to the master ratio (negative shrinks).
    MasterRatio(f64),
    /// Add to the master count (negative removes).
    IncMaster(i32),
    /// Next layout from `general.cycle_layouts`.
    CycleLayout,
    /// Set the primary tag's layout.
    SetLayout(LayoutName),
    /// Tree layout: the next window opens beside (h) or below (v) the
    /// focused one (i3 `split`).
    Split(Orient),
    /// Tree layout: the focused window's container becomes a split,
    /// tabbed or stacked container (i3 `layout`).
    Container(ContainerKind),
    ToggleFloating,
    ToggleFullscreen,
    ToggleSticky,
    /// Show/hide the named scratchpad.
    ScratchpadToggle(String),
    /// Make the focused window the named scratchpad.
    ScratchpadMove(String),
    /// Mark the focused window.
    Mark(String),
    /// Focus a marked window.
    FocusMark(String),
    FocusOutput(OutputTarget),
    MoveToOutput(OutputTarget),
    /// Re-read wm.toml and the appearance settings.
    Reload,
    /// Leave the session.
    Exit,
    /// Do nothing (unbinds a default binding).
    None,
}

impl Action {
    /// Every verb, for error messages.
    pub const VERBS: &'static [&'static str] = &[
        "spawn",
        "close",
        "view",
        "toggle_view",
        "view_previous",
        "view_relative",
        "dpms",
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

fn name_arg(verb: &str, arg: Option<&str>) -> Result<String, String> {
    arg.map(str::to_owned)
        .ok_or_else(|| format!("{verb}: missing name"))
}

/// Split an argument string like a minimal POSIX shell word splitter:
/// whitespace separates words, `'…'` and `"…"` group (no escapes inside
/// single quotes; `\"` and `\\` inside double quotes; `\x` outside).
/// No expansion of any kind — this is not a shell.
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

/// Modifier set of a key combination.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub logo: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A key combination: modifiers plus one keysym (stored lower-cased, as
/// bindings match the unshifted symbol).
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

/// Lower-case a keysym the way bindings compare them.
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
        // `Super++` style: a literal plus is spelled `plus`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_parse() {
        assert_eq!("split v".parse(), Ok(Action::Split(Orient::V)));
        assert_eq!(
            "container tabbed".parse(),
            Ok(Action::Container(ContainerKind::Tabbed))
        );
        assert!("container grid".parse::<Action>().is_err());
        assert_eq!("view_relative +1".parse(), Ok(Action::ViewRelative(1)));
        assert_eq!("view_relative -1".parse(), Ok(Action::ViewRelative(-1)));
        assert!("view_relative 0".parse::<Action>().is_err());
        assert_eq!("dpms off".parse(), Ok(Action::Dpms(Some(false))));
        assert_eq!("dpms toggle".parse(), Ok(Action::Dpms(None)));
        assert_eq!("view 1".parse(), Ok(Action::View(0)));
        assert_eq!("view 9".parse(), Ok(Action::View(8)));
        assert_eq!("toggle_view 3".parse(), Ok(Action::ToggleView(2)));
        assert_eq!("move_to_tag 2".parse(), Ok(Action::MoveToTag(1)));
        assert_eq!("focus next".parse(), Ok(Action::FocusNext));
        assert_eq!("focus left".parse(), Ok(Action::FocusDir(Dir::Left)));
        assert_eq!("master_ratio -0.05".parse(), Ok(Action::MasterRatio(-0.05)));
        assert_eq!("master_ratio +0.05".parse(), Ok(Action::MasterRatio(0.05)));
        assert_eq!("inc_master -1".parse(), Ok(Action::IncMaster(-1)));
        assert_eq!(
            "layout monocle".parse(),
            Ok(Action::SetLayout(LayoutName(LayoutMode::Auto(
                Layout::Monocle
            ))))
        );
        assert_eq!(
            "spawn foot -e 'htop -d 5'".parse(),
            Ok(Action::Spawn(vec![
                "foot".into(),
                "-e".into(),
                "htop -d 5".into()
            ]))
        );
        assert_eq!(
            "scratchpad_toggle term".parse(),
            Ok(Action::ScratchpadToggle("term".into()))
        );
        assert_eq!("  exit  ".parse(), Ok(Action::Exit));
    }

    #[test]
    fn action_errors_are_specific() {
        let e = |s: &str| s.parse::<Action>().unwrap_err();
        assert!(e("view 0").contains("1..=32"));
        assert!(e("view 33").contains("1..=32"));
        assert!(e("view").contains("missing tag"));
        assert!(e("view 1 2").contains("one argument"));
        assert!(e("close now").contains("no arguments"));
        assert!(e("focus sideways").contains("expected next"));
        assert!(e("layout spirals").contains("unknown layout"));
        assert!(e("spawn").contains("missing program"));
        assert!(e("spawn 'foot").contains("unterminated"));
        assert!(e("frobnicate").contains("unknown action"));
        assert!(e("master_ratio big").contains("delta"));
        assert!(e("").contains("empty"));
    }

    #[test]
    fn every_layout_name_roundtrips() {
        for n in LayoutName::NAMES {
            let l: LayoutName = n.parse().unwrap();
            assert_eq!(l.name(), *n);
        }
    }

    #[test]
    fn words_split_without_a_shell() {
        assert_eq!(
            split_words(r#"a "b c" d\ e 'f "g"' "h\"i" $HOME;"#).unwrap(),
            vec!["a", "b c", "d e", r#"f "g""#, "h\"i", "$HOME;"]
        );
        assert_eq!(split_words("  ").unwrap(), Vec::<String>::new());
        assert_eq!(split_words("''").unwrap(), vec![""]);
    }

    #[test]
    fn key_combos_parse() {
        let c: KeyCombo = "Super+Shift+Return".parse().unwrap();
        assert!(c.mods.logo && c.mods.shift && !c.mods.ctrl && !c.mods.alt);
        assert_eq!(c.sym, Keysym::Return);
        // Case-insensitive, normalized to lower case.
        let q: KeyCombo = "super+Q".parse().unwrap();
        assert_eq!(q.sym, Keysym::q);
        assert_eq!(q.to_string(), "Super+q");
        let one: KeyCombo = "Super+Ctrl+1".parse().unwrap();
        assert_eq!(one.sym, Keysym::_1);
        let minus: KeyCombo = "Super+minus".parse().unwrap();
        assert_eq!(minus.sym, Keysym::minus);
        assert!("Super+Hyper+q".parse::<KeyCombo>().is_err());
        assert!("Super+Super+q".parse::<KeyCombo>().is_err());
        assert!("Super+nosuchkey".parse::<KeyCombo>().is_err());
        assert!("Super+".parse::<KeyCombo>().is_err());
    }
}
