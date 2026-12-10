use std::time::Duration;

use rot_kdbx::{Database, Entry, Group};
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_sys::secret::Secret;

use crate::error::{self, Result, VaultError};
use crate::refs;

pub const DEFAULT_SEQUENCE: &str = "{USERNAME}{TAB}{PASSWORD}{ENTER}";

const MAX_REPEAT: usize = 100;
const MAX_DELAY_MS: u64 = 10_000;

const FUNCTION_KEYS: [&str; 16] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15",
    "F16",
];

const KEYPAD_DIGITS: [&str; 10] = [
    "KP_0", "KP_1", "KP_2", "KP_3", "KP_4", "KP_5", "KP_6", "KP_7", "KP_8", "KP_9",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    fn with(self, other: Mods) -> Mods {
        Mods {
            shift: self.shift || other.shift,
            ctrl: self.ctrl || other.ctrl,
            alt: self.alt || other.alt,
        }
    }

    fn names(self) -> impl Iterator<Item = &'static str> {
        [
            (self.shift, "shift"),
            (self.ctrl, "ctrl"),
            (self.alt, "alt"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
    }

    fn any(self) -> bool {
        self.shift || self.ctrl || self.alt
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    Named(&'static str),
    Char(char),
}

#[derive(Clone, Debug)]
pub enum Step {
    Text(Secret),
    Press { mods: Mods, key: Pressed },
    Delay(u64),
    Pace(u64),
    Clear,
}

pub fn enabled(chain: &[&Group], entry: &Entry) -> bool {
    entry.auto_type.enabled
        && chain
            .iter()
            .rev()
            .find_map(|g| g.enable_auto_type)
            .unwrap_or(true)
}

pub fn default_sequence<'a>(chain: &[&'a Group], entry: &'a Entry) -> &'a str {
    if !entry.auto_type.default_sequence.is_empty() {
        return &entry.auto_type.default_sequence;
    }
    chain
        .iter()
        .rev()
        .map(|g| g.default_sequence.as_str())
        .find(|s| !s.is_empty())
        .unwrap_or(DEFAULT_SEQUENCE)
}

fn glob(pattern: &[char], text: &[char]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some(('*', rest)) => (0..=text.len()).any(|i| text.get(i..).is_some_and(|t| glob(rest, t))),
        Some((p, rest)) => text
            .split_first()
            .is_some_and(|(t, tail)| p == t && glob(rest, tail)),
    }
}

fn window_matches(pattern: &str, window: &str) -> bool {
    let fold = |s: &str| s.to_lowercase().chars().collect::<Vec<char>>();
    glob(&fold(pattern), &fold(window))
}

pub fn choose<'a>(chain: &[&'a Group], entry: &'a Entry, window: Option<&str>) -> Option<&'a str> {
    let Some(window) = window else {
        return Some(default_sequence(chain, entry));
    };
    let associated = entry
        .auto_type
        .associations
        .iter()
        .find(|a| window_matches(&a.window, window));
    if let Some(a) = associated {
        return Some(if a.sequence.is_empty() {
            default_sequence(chain, entry)
        } else {
            &a.sequence
        });
    }
    let title = entry.field(crate::view::TITLE).map_or("", |v| v.as_str());
    (!title.is_empty() && window.to_lowercase().contains(&title.to_lowercase()))
        .then(|| default_sequence(chain, entry))
}

pub fn matches(chain: &[&Group], entry: &Entry, window: &str) -> bool {
    enabled(chain, entry) && choose(chain, entry, Some(window)).is_some()
}

fn named(name: &str) -> Option<&'static str> {
    let upper = name.to_ascii_uppercase();
    let numbered = |prefix: &str, table: &[&'static str], base: usize| {
        let n: usize = upper.strip_prefix(prefix)?.parse().ok()?;
        table.get(n.checked_sub(base)?).copied()
    };
    let fixed = match upper.as_str() {
        "TAB" => "Tab",
        "ENTER" => "Return",
        "SPACE" => "space",
        "BACKSPACE" | "BS" | "BKSP" => "BackSpace",
        "DELETE" | "DEL" => "Delete",
        "INSERT" | "INS" => "Insert",
        "HOME" => "Home",
        "END" => "End",
        "PGUP" => "Prior",
        "PGDN" => "Next",
        "UP" => "Up",
        "DOWN" => "Down",
        "LEFT" => "Left",
        "RIGHT" => "Right",
        "ESC" | "ESCAPE" => "Escape",
        "CAPSLOCK" => "Caps_Lock",
        "NUMLOCK" => "Num_Lock",
        "SCROLLLOCK" => "Scroll_Lock",
        "BREAK" => "Pause",
        "PRTSC" => "Print",
        "WIN" | "LWIN" => "Super_L",
        "RWIN" => "Super_R",
        "APPS" => "Menu",
        "ADD" => "KP_Add",
        "SUBTRACT" => "KP_Subtract",
        "MULTIPLY" => "KP_Multiply",
        "DIVIDE" => "KP_Divide",
        _ => "",
    };
    if !fixed.is_empty() {
        return Some(fixed);
    }
    numbered("F", &FUNCTION_KEYS, 1).or_else(|| numbered("NUMPAD", &KEYPAD_DIGITS, 0))
}

struct Compiler<'a> {
    db: &'a Database,
    entry: &'a Entry,
    now: i64,
    chars: Vec<char>,
    at: usize,
    steps: Vec<Step>,
    text: String,
}

impl Compiler<'_> {
    fn next(&mut self) -> Option<char> {
        let c = self.chars.get(self.at).copied();
        self.at += 1;
        c
    }

    fn flush(&mut self) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.steps.push(Step::Text(Secret::new(text)));
        }
    }

    fn step(&mut self, step: Step) {
        self.flush();
        self.steps.push(step);
    }

    fn literal(&mut self, c: char, mods: Mods) {
        if mods.any() {
            self.step(Step::Press {
                mods,
                key: Pressed::Char(c),
            });
        } else {
            self.text.push(c);
        }
    }

    fn sequence(&mut self, group: bool, inherited: Mods) {
        let mut prefix = Mods::default();
        while let Some(c) = self.next() {
            let mods = inherited.with(prefix);
            match c {
                '+' => {
                    prefix.shift = true;
                    continue;
                }
                '^' => {
                    prefix.ctrl = true;
                    continue;
                }
                '%' => {
                    prefix.alt = true;
                    continue;
                }
                ')' if group => return,
                '(' => self.sequence(true, mods),
                '~' => self.step(Step::Press {
                    mods,
                    key: Pressed::Named("Return"),
                }),
                '{' => self.brace(mods),
                other => self.literal(other, mods),
            }
            prefix = Mods::default();
        }
    }

    fn brace(&mut self, mods: Mods) {
        let start = self.at;
        let mut inner = String::new();
        if self.chars.get(self.at) == Some(&'}') {
            self.at += 1;
            inner.push('}');
        }
        loop {
            match self.next() {
                Some('}') => break,
                Some(c) => inner.push(c),
                None => {
                    self.at = start;
                    self.literal('{', mods);
                    return;
                }
            }
        }
        self.token(&inner, mods);
    }

    fn token(&mut self, inner: &str, mods: Mods) {
        if let Some(value) = refs::placeholder(self.db, self.entry, inner, self.now) {
            self.flush();
            self.steps
                .push(Step::Text(Secret::new(value.as_str().to_string())));
            return;
        }
        let (name, arg) = match inner.split_once(char::is_whitespace) {
            Some((name, arg)) => (name, Some(arg.trim())),
            None => (inner, None),
        };
        let number = arg.and_then(|a| a.parse::<u64>().ok());
        let upper = name.to_ascii_uppercase();
        if upper == "DELAY" {
            self.step(Step::Delay(number.unwrap_or(0).min(MAX_DELAY_MS)));
        } else if let Some(ms) = upper.strip_prefix("DELAY=") {
            let ms = ms.parse::<u64>().unwrap_or(0).min(MAX_DELAY_MS);
            self.step(Step::Pace(ms));
        } else if upper == "CLEARFIELD" {
            self.step(Step::Clear);
        } else {
            let repeat = usize::try_from(number.unwrap_or(1))
                .unwrap_or(1)
                .clamp(1, MAX_REPEAT);
            let mut chars = name.chars();
            let key = match (named(name), chars.next(), chars.next()) {
                (Some(key), _, _) => Pressed::Named(key),
                (None, Some(c), None) => Pressed::Char(c),
                _ => return,
            };
            for _ in 0..repeat {
                match key {
                    Pressed::Char(c) => self.literal(c, mods),
                    Pressed::Named(_) => self.step(Step::Press { mods, key }),
                }
            }
        }
    }
}

pub fn compile(db: &Database, entry: &Entry, sequence: &str, now: i64) -> Vec<Step> {
    let mut compiler = Compiler {
        db,
        entry,
        now,
        chars: sequence.chars().collect(),
        at: 0,
        steps: Vec::new(),
        text: String::new(),
    };
    compiler.sequence(false, Mods::default());
    compiler.flush();
    compiler.steps
}

fn cancelled() -> VaultError {
    VaultError::Invalid("auto-type was cancelled".into())
}

fn wtype(pace: u64) -> Result<Cmd> {
    let cmd = error::tool("wtype")?;
    Ok(if pace > 0 {
        cmd.arg("-d").arg(pace.to_string())
    } else {
        cmd
    })
}

fn press(pace: u64, mods: Mods, key: Pressed, cancel: &CancelToken) -> Result<()> {
    let mut cmd = wtype(pace)?;
    for name in mods.names() {
        cmd = cmd.arg("-M").arg(name);
    }
    cmd = match key {
        Pressed::Named(name) => cmd.arg("-k").arg(name),
        Pressed::Char('-') => cmd.arg("-k").arg("minus"),
        Pressed::Char(c) => cmd.arg(c.to_string()),
    };
    for name in mods.names() {
        cmd = cmd.arg("-m").arg(name);
    }
    finish(&cmd, cancel)
}

fn finish(cmd: &Cmd, cancel: &CancelToken) -> Result<()> {
    let done = cmd
        .capture(cancel)
        .map_err(|e| VaultError::Invalid(format!("{e:#}")))?;
    if cancel.is_cancelled() {
        return Err(cancelled());
    }
    if done.success() {
        Ok(())
    } else {
        Err(VaultError::Invalid(done.describe_failure("wtype")))
    }
}

pub fn run(steps: &[Step], cancel: &CancelToken) -> Result<()> {
    let mut pace = 0;
    for step in steps {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        match step {
            Step::Delay(ms) => {
                if cancel.wait_timeout(Duration::from_millis(*ms)) {
                    return Err(cancelled());
                }
            }
            Step::Pace(ms) => pace = *ms,
            Step::Text(text) if text.is_empty() => {}
            Step::Text(text) => {
                let cmd = wtype(pace)?.arg("-").stdin_secret(text.clone());
                finish(&cmd, cancel)?;
            }
            Step::Press { mods, key } => press(pace, *mods, *key, cancel)?,
            Step::Clear => {
                let ctrl = Mods {
                    ctrl: true,
                    ..Mods::default()
                };
                press(pace, ctrl, Pressed::Char('a'), cancel)?;
                press(pace, Mods::default(), Pressed::Named("BackSpace"), cancel)?;
            }
        }
    }
    Ok(())
}
