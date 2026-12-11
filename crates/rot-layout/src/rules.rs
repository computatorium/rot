use crate::floating::Position;
use crate::state::Tags;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "String", into = "String"))]
pub enum Pattern {
    Any,

    Exact(String),

    Prefix(String),

    Suffix(String),

    Contains(String),
}

impl Pattern {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum WindowKind {
    #[default]
    Normal,

    Dialog,

    Utility,

    Popup,
}

#[derive(Clone, Copy, Debug)]
pub struct Subject<'a> {
    pub app_id: &'a str,

    pub title: &'a str,

    pub tag: &'a str,

    pub kind: WindowKind,

    pub transient: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct RuleMatch {
    pub app_id: Option<Pattern>,

    pub title: Option<Pattern>,

    pub tag: Option<Pattern>,

    pub kind: Option<WindowKind>,

    pub transient: Option<bool>,
}

impl RuleMatch {
    pub fn matches(&self, s: &Subject<'_>) -> bool {
        self.app_id.as_ref().is_none_or(|p| p.matches(s.app_id))
            && self.title.as_ref().is_none_or(|p| p.matches(s.title))
            && self.tag.as_ref().is_none_or(|p| p.matches(s.tag))
            && self.kind.is_none_or(|k| k == s.kind)
            && self.transient.is_none_or(|t| t == s.transient)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct RuleActions {
    pub floating: Option<bool>,

    pub tags: Option<Tags>,

    pub output: Option<String>,

    pub size: Option<(f64, f64)>,

    pub position: Option<Position>,

    pub fullscreen: Option<bool>,

    pub no_focus: Option<bool>,

    pub scratchpad: Option<String>,

    pub above: Option<bool>,

    pub sticky: Option<bool>,

    pub maximized: Option<bool>,

    pub no_border: Option<bool>,

    pub opacity: Option<f32>,

    pub remember: Option<bool>,

    pub skip_switcher: Option<bool>,
}

impl RuleActions {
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
        set(&mut self.above, &later.above);
        set(&mut self.sticky, &later.sticky);
        set(&mut self.maximized, &later.maximized);
        set(&mut self.no_border, &later.no_border);
        set(&mut self.opacity, &later.opacity);
        set(&mut self.remember, &later.remember);
        set(&mut self.skip_switcher, &later.skip_switcher);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, deny_unknown_fields))]
pub struct Rule {
    #[cfg_attr(feature = "serde", serde(rename = "match"))]
    pub matches: RuleMatch,

    pub actions: RuleActions,
}

pub fn resolve(rules: &[Rule], s: &Subject<'_>) -> RuleActions {
    let mut out = RuleActions::default();
    for r in rules.iter().filter(|r| r.matches.matches(s)) {
        out.merge(&r.actions);
    }
    out
}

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
