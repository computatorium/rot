//! Window rules.
//!
//! Semantics: **all matching rules apply, in order; a later rule's set
//! fields override earlier ones** (unset fields leave earlier values alone).
//! [`default_rules`] go first so user rules appended after them win.

use crate::floating::Position;
use crate::state::Tags;

/// A string pattern without regex: `exact`, `prefix*`, `*suffix`,
/// `*contains*`, or `*` (anything). Case-sensitive.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "String", into = "String"))]
pub enum Pattern {
    /// Matches anything (`*`).
    Any,
    /// Whole-string equality.
    Exact(String),
    /// `prefix*`.
    Prefix(String),
    /// `*suffix`.
    Suffix(String),
    /// `*contains*`.
    Contains(String),
}

impl Pattern {
    /// Parse the glob-lite syntax described on [`Pattern`].
    pub fn parse(s: &str) -> Pattern {
        let (lead, trail) = (s.starts_with('*'), s.ends_with('*'));
        match (lead, trail) {
            _ if s == "*" => Pattern::Any,
            (true, true) => Pattern::Contains(s[1..s.len() - 1].to_owned()),
            (false, true) => Pattern::Prefix(s[..s.len() - 1].to_owned()),
            (true, false) => Pattern::Suffix(s[1..].to_owned()),
            (false, false) => Pattern::Exact(s.to_owned()),
        }
    }

    /// True if `s` matches.
    pub fn matches(&self, s: &str) -> bool {
        match self {
            Pattern::Any => true,
            Pattern::Exact(p) => s == p,
            Pattern::Prefix(p) => s.starts_with(p.as_str()),
            Pattern::Suffix(p) => s.ends_with(p.as_str()),
            Pattern::Contains(p) => s.contains(p.as_str()),
        }
    }
}

impl From<String> for Pattern {
    fn from(s: String) -> Self {
        Pattern::parse(&s)
    }
}

impl From<Pattern> for String {
    fn from(p: Pattern) -> Self {
        match p {
            Pattern::Any => "*".into(),
            Pattern::Exact(s) => s,
            Pattern::Prefix(s) => format!("{s}*"),
            Pattern::Suffix(s) => format!("*{s}"),
            Pattern::Contains(s) => format!("*{s}*"),
        }
    }
}

/// Window type as reported by the shell protocol.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum WindowKind {
    /// An ordinary toplevel.
    #[default]
    Normal,
    /// A dialog (e.g. xdg-dialog-v1 modal, X11 `_NET_WM_WINDOW_TYPE_DIALOG`).
    Dialog,
    /// A utility/toolbox window.
    Utility,
    /// A transient popup the client positions itself (X11 menus, tooltips
    /// and notifications that are not override-redirect): floats where it
    /// asked to be and never takes focus.
    Popup,
}

/// The facts a rule matches against.
#[derive(Clone, Copy, Debug)]
pub struct Subject<'a> {
    /// Wayland app_id or X11 class.
    pub app_id: &'a str,
    /// Window title.
    pub title: &'a str,
    /// Window type.
    pub kind: WindowKind,
    /// True if the window has a parent.
    pub transient: bool,
}

/// Conditions; every set field must match (unset = don't care).
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct RuleMatch {
    /// app_id pattern.
    pub app_id: Option<Pattern>,
    /// Title pattern.
    pub title: Option<Pattern>,
    /// Window type.
    pub kind: Option<WindowKind>,
    /// Whether the window has a parent.
    pub transient: Option<bool>,
}

impl RuleMatch {
    /// True if every set condition holds for `s`.
    pub fn matches(&self, s: &Subject<'_>) -> bool {
        self.app_id.as_ref().is_none_or(|p| p.matches(s.app_id))
            && self.title.as_ref().is_none_or(|p| p.matches(s.title))
            && self.kind.is_none_or(|k| k == s.kind)
            && self.transient.is_none_or(|t| t == s.transient)
    }
}

/// Effects; unset fields leave the default (or an earlier rule's value).
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct RuleActions {
    /// Float (true) or tile (false).
    pub floating: Option<bool>,
    /// Tags to place the window on.
    pub tags: Option<Tags>,
    /// Output name to open on.
    pub output: Option<String>,
    /// Floating size, logical px.
    pub size: Option<(f64, f64)>,
    /// Floating placement strategy.
    pub position: Option<Position>,
    /// Start fullscreen.
    pub fullscreen: Option<bool>,
    /// Do not give the window focus when it opens.
    pub no_focus: Option<bool>,
    /// Make it the named scratchpad (starts hidden).
    pub scratchpad: Option<String>,
}

impl RuleActions {
    /// Overlay `later` on `self`: every field set in `later` wins.
    pub fn merge(&mut self, later: &RuleActions) {
        fn set<T: Clone>(a: &mut Option<T>, b: &Option<T>) {
            if b.is_some() {
                a.clone_from(b);
            }
        }
        set(&mut self.floating, &later.floating);
        set(&mut self.tags, &later.tags);
        set(&mut self.output, &later.output);
        set(&mut self.size, &later.size);
        set(&mut self.position, &later.position);
        set(&mut self.fullscreen, &later.fullscreen);
        set(&mut self.no_focus, &later.no_focus);
        set(&mut self.scratchpad, &later.scratchpad);
    }
}

/// A rule: when `matches`, apply `actions`.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct Rule {
    /// Conditions.
    #[cfg_attr(feature = "serde", serde(rename = "match"))]
    pub matches: RuleMatch,
    /// Effects.
    pub actions: RuleActions,
}

/// Fold all matching rules in order (later overrides earlier).
pub fn resolve(rules: &[Rule], s: &Subject<'_>) -> RuleActions {
    let mut out = RuleActions::default();
    for r in rules.iter().filter(|r| r.matches.matches(s)) {
        out.merge(&r.actions);
    }
    out
}

/// Built-in rules: dialogs, utility windows and transients float centred.
pub fn default_rules() -> Vec<Rule> {
    let float_centered = RuleActions {
        floating: Some(true),
        position: Some(Position::Center),
        ..Default::default()
    };
    let on = |m: RuleMatch| Rule {
        matches: m,
        actions: float_centered.clone(),
    };
    vec![
        on(RuleMatch {
            kind: Some(WindowKind::Dialog),
            ..Default::default()
        }),
        on(RuleMatch {
            kind: Some(WindowKind::Utility),
            ..Default::default()
        }),
        on(RuleMatch {
            transient: Some(true),
            ..Default::default()
        }),
        Rule {
            matches: RuleMatch {
                kind: Some(WindowKind::Popup),
                ..Default::default()
            },
            actions: RuleActions {
                floating: Some(true),
                no_focus: Some(true),
                ..Default::default()
            },
        },
    ]
}
