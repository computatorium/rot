use std::fmt;

use crate::widget::{Key, KeyPress, Mods};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub mods: Mods,
    pub key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,

    Focused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutError {
    Parse {
        spec: String,
        why: String,
    },

    Conflict {
        chord: String,
        existing: String,
        wanted: String,
    },
}

impl fmt::Display for ShortcutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShortcutError::Parse { spec, why } => write!(f, "shortcut {spec:?}: {why}"),
            ShortcutError::Conflict {
                chord,
                existing,
                wanted,
            } => write!(
                f,
                "shortcut {chord} is already bound to {existing}; not binding it to {wanted}"
            ),
        }
    }
}

impl std::error::Error for ShortcutError {}

fn key_name(k: Key) -> String {
    match k {
        Key::Escape => "Esc".into(),
        Key::Enter => "Enter".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace => "Backspace".into(),
        Key::Delete => "Delete".into(),
        Key::Insert => "Insert".into(),
        Key::Left => "Left".into(),
        Key::Right => "Right".into(),
        Key::Up => "Up".into(),
        Key::Down => "Down".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::Space => "Space".into(),
        Key::Menu => "Menu".into(),
        Key::F(n) => format!("F{n}"),
        Key::Char(c) => c.to_uppercase().collect(),
        Key::Other => "?".into(),
    }
}

fn parse_key(t: &str) -> Option<Key> {
    let l = t.to_lowercase();
    Some(match l.as_str() {
        "esc" | "escape" => Key::Escape,
        "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" | "ins" => Key::Insert,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" | "pgdown" => Key::PageDown,
        "space" => Key::Space,
        "menu" => Key::Menu,
        _ => {
            if let Some(n) = l.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                return (1..=24).contains(&n).then_some(Key::F(n));
            }
            let mut cs = l.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) if !c.is_control() && !c.is_whitespace() => Key::Char(c),
                _ => return None,
            }
        }
    })
}

impl Chord {
    pub fn parse(spec: &str) -> Result<Chord, ShortcutError> {
        let err = |why: &str| ShortcutError::Parse {
            spec: spec.to_string(),
            why: why.to_string(),
        };
        let s = spec.trim();

        let (mods_part, key_part) = if let Some(head) = s.strip_suffix("++") {
            (head.to_string(), "+".to_string())
        } else if s == "+" {
            (String::new(), "+".to_string())
        } else {
            match s.rsplit_once('+') {
                Some((m, k)) => (m.to_string(), k.to_string()),
                None => (String::new(), s.to_string()),
            }
        };
        let mut mods = Mods::default();
        for m in mods_part.split('+').filter(|m| !m.is_empty()) {
            let slot = match m.trim().to_lowercase().as_str() {
                "ctrl" | "control" => &mut mods.ctrl,
                "alt" => &mut mods.alt,
                "shift" => &mut mods.shift,
                "super" | "logo" | "meta" | "win" => &mut mods.logo,
                other => return Err(err(&format!("unknown modifier {other:?}"))),
            };
            if *slot {
                return Err(err("a modifier is repeated"));
            }
            *slot = true;
        }
        if key_part.is_empty() {
            return Err(err("no key"));
        }
        let key = parse_key(key_part.trim()).ok_or_else(|| err("unknown key"))?;
        Ok(Chord { mods, key })
    }

    pub fn matches(&self, k: &KeyPress) -> bool {
        self.key == k.key && self.mods == k.mods
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.mods.alt {
            f.write_str("Alt+")?;
        }
        if self.mods.shift {
            f.write_str("Shift+")?;
        }
        if self.mods.logo {
            f.write_str("Super+")?;
        }
        f.write_str(&key_name(self.key))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    command: String,
    chord: Chord,
    scope: Scope,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shortcuts {
    bindings: Vec<Binding>,
}

impl Shortcuts {
    pub fn bind(&mut self, command: &str, spec: &str, scope: Scope) -> Result<(), ShortcutError> {
        let chord = Chord::parse(spec)?;
        if let Some(b) = self.bindings.iter().find(|b| b.chord == chord) {
            if b.command == command {
                return Ok(());
            }
            return Err(ShortcutError::Conflict {
                chord: chord.to_string(),
                existing: b.command.clone(),
                wanted: command.to_string(),
            });
        }
        self.bindings.push(Binding {
            command: command.to_string(),
            chord,
            scope,
        });
        Ok(())
    }

    pub fn unbind(&mut self, command: &str) {
        self.bindings.retain(|b| b.command != command);
    }

    pub fn bind_all<'a>(
        &mut self,
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
        scope: Scope,
    ) -> Vec<ShortcutError> {
        pairs
            .into_iter()
            .filter_map(|(c, s)| self.bind(c, s, scope).err())
            .collect()
    }

    pub fn lookup(&self, k: &KeyPress, scope: Scope) -> Option<&str> {
        self.bindings
            .iter()
            .find(|b| b.scope == scope && b.chord.matches(k))
            .map(|b| b.command.as_str())
    }

    pub fn is_bound(&self, command: &str) -> bool {
        self.bindings.iter().any(|b| b.command == command)
    }

    pub fn triggers(&self, command: &str, k: &KeyPress) -> bool {
        self.bindings
            .iter()
            .any(|b| b.command == command && b.chord.matches(k))
    }

    pub fn chord_for(&self, command: &str) -> Option<String> {
        self.bindings
            .iter()
            .find(|b| b.command == command)
            .map(|b| b.chord.to_string())
    }
}
