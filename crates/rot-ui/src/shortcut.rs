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

    pub fn chord_for(&self, command: &str) -> Option<String> {
        self.bindings
            .iter()
            .find(|b| b.command == command)
            .map(|b| b.chord.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(spec: &str) -> KeyPress {
        let c = Chord::parse(spec).unwrap();
        KeyPress::new(c.key).with_mods(c.mods)
    }

    #[test]
    fn parses_and_prints_canonically() {
        let c = Chord::parse("shift+ctrl+s").unwrap();
        assert!(c.mods.ctrl && c.mods.shift && !c.mods.alt);
        assert_eq!(c.key, Key::Char('s'));
        assert_eq!(c.to_string(), "Ctrl+Shift+S");
        assert_eq!(Chord::parse("Alt+F4").unwrap().key, Key::F(4));
        assert_eq!(Chord::parse("Ctrl++").unwrap().key, Key::Char('+'));
        assert_eq!(
            Chord::parse("Ctrl+PgDn").unwrap().to_string(),
            "Ctrl+PageDown"
        );
        assert_eq!(Chord::parse("Esc").unwrap().to_string(), "Esc");
        assert_eq!(
            Chord::parse("Super+Return").unwrap().to_string(),
            "Super+Enter"
        );
        for s in ["Ctrl+Alt+Delete", "Ctrl+,", "Shift+F10", "Menu"] {
            let c = Chord::parse(s).unwrap();
            assert_eq!(Chord::parse(&c.to_string()).unwrap(), c);
        }
    }

    #[test]
    fn rejects_garbage_with_a_reason() {
        for bad in [
            "",
            "Ctrl+",
            "Hyper+S",
            "Ctrl+Ctrl+S",
            "Ctrl+F99",
            "Ctrl+Foo",
        ] {
            assert!(
                matches!(Chord::parse(bad), Err(ShortcutError::Parse { .. })),
                "{bad:?}"
            );
        }
        let e = Chord::parse("Hyper+S").unwrap_err().to_string();
        assert!(e.contains("unknown modifier"), "{e}");
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let c = Chord::parse("Ctrl+S").unwrap();
        assert!(c.matches(&press("Ctrl+S")));
        assert!(!c.matches(&press("Ctrl+Shift+S")));
        assert!(!c.matches(&press("S")));
    }

    #[test]
    fn conflicts_are_reported_and_refused() {
        let mut s = Shortcuts::default();
        s.bind("file.save", "Ctrl+S", Scope::Global).unwrap();
        s.bind("file.save", "Ctrl+S", Scope::Global).unwrap();
        let e = s.bind("file.saveas", "ctrl+s", Scope::Global).unwrap_err();
        assert_eq!(
            e,
            ShortcutError::Conflict {
                chord: "Ctrl+S".into(),
                existing: "file.save".into(),
                wanted: "file.saveas".into(),
            }
        );
        assert!(e.to_string().contains("already bound to file.save"));
        assert_eq!(s.lookup(&press("Ctrl+S"), Scope::Global), Some("file.save"));
        s.unbind("file.save");
        s.bind("file.saveas", "Ctrl+S", Scope::Global).unwrap();
        let errs = s.bind_all(
            [("a", "Ctrl+Q"), ("b", "Ctrl+Q"), ("c", "Nope+X")],
            Scope::Global,
        );
        assert_eq!(errs.len(), 2);
    }

    #[test]
    fn scopes_and_chord_display() {
        let mut s = Shortcuts::default();
        s.bind("quit", "Ctrl+Q", Scope::Global).unwrap();
        s.bind("rename", "F2", Scope::Focused).unwrap();
        assert_eq!(s.lookup(&press("F2"), Scope::Global), None);
        assert_eq!(s.lookup(&press("F2"), Scope::Focused), Some("rename"));
        assert_eq!(s.chord_for("quit").as_deref(), Some("Ctrl+Q"));
        assert_eq!(s.chord_for("nothing"), None);
    }
}
