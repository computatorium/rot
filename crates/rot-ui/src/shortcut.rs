use std::fmt;

use rot_core::chord::ChordKey;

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

fn key_of(k: ChordKey) -> Key {
    match k {
        ChordKey::Escape => Key::Escape,
        ChordKey::Enter => Key::Enter,
        ChordKey::Tab => Key::Tab,
        ChordKey::Backspace => Key::Backspace,
        ChordKey::Delete => Key::Delete,
        ChordKey::Insert => Key::Insert,
        ChordKey::Left => Key::Left,
        ChordKey::Right => Key::Right,
        ChordKey::Up => Key::Up,
        ChordKey::Down => Key::Down,
        ChordKey::Home => Key::Home,
        ChordKey::End => Key::End,
        ChordKey::PageUp => Key::PageUp,
        ChordKey::PageDown => Key::PageDown,
        ChordKey::Space => Key::Space,
        ChordKey::Menu => Key::Menu,
        ChordKey::F(n) => Key::F(n),
        ChordKey::Char(c) => Key::Char(c),
    }
}

fn chord_key_of(k: Key) -> Option<ChordKey> {
    Some(match k {
        Key::Escape => ChordKey::Escape,
        Key::Enter => ChordKey::Enter,
        Key::Tab => ChordKey::Tab,
        Key::Backspace => ChordKey::Backspace,
        Key::Delete => ChordKey::Delete,
        Key::Insert => ChordKey::Insert,
        Key::Left => ChordKey::Left,
        Key::Right => ChordKey::Right,
        Key::Up => ChordKey::Up,
        Key::Down => ChordKey::Down,
        Key::Home => ChordKey::Home,
        Key::End => ChordKey::End,
        Key::PageUp => ChordKey::PageUp,
        Key::PageDown => ChordKey::PageDown,
        Key::Space => ChordKey::Space,
        Key::Menu => ChordKey::Menu,
        Key::F(n) => ChordKey::F(n),
        Key::Char(c) => ChordKey::Char(c),
        Key::Other => return None,
    })
}

impl Chord {
    pub fn parse(spec: &str) -> Result<Chord, ShortcutError> {
        let c = rot_core::chord::Chord::parse(spec).map_err(|why| ShortcutError::Parse {
            spec: spec.to_string(),
            why,
        })?;
        Ok(Chord {
            mods: Mods {
                ctrl: c.ctrl,
                alt: c.alt,
                shift: c.shift,
                logo: c.logo,
            },
            key: key_of(c.key),
        })
    }

    pub fn of(k: &KeyPress) -> Option<Chord> {
        chord_key_of(k.key)?;
        Some(Chord {
            mods: k.mods,
            key: k.key,
        })
    }

    pub fn matches(&self, k: &KeyPress) -> bool {
        self.key == k.key && self.mods == k.mods
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match chord_key_of(self.key) {
            Some(key) => write!(
                f,
                "{}",
                rot_core::chord::Chord {
                    ctrl: self.mods.ctrl,
                    alt: self.mods.alt,
                    shift: self.mods.shift,
                    logo: self.mods.logo,
                    key,
                }
            ),
            None => f.write_str("?"),
        }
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

    pub fn owner_of(&self, chord: &Chord) -> Option<&str> {
        self.bindings
            .iter()
            .find(|b| b.chord == *chord)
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

    pub fn triggered<C: rot_base::Named>(&self, k: &KeyPress) -> Option<C> {
        self.bindings
            .iter()
            .filter(|b| b.chord.matches(k))
            .find_map(|b| C::parse(&b.command))
    }

    pub fn chords_for(&self, command: &str) -> Vec<String> {
        self.bindings
            .iter()
            .filter(|b| b.command == command)
            .map(|b| b.chord.to_string())
            .collect()
    }

    pub fn chord_for(&self, command: &str) -> Option<String> {
        self.bindings
            .iter()
            .find(|b| b.command == command)
            .map(|b| b.chord.to_string())
    }
}
