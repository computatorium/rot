//! Shortcut registry: one per window ([`crate::Ui`]).
//!
//! A shortcut binds a chord (`"Ctrl+Shift+S"`) to a command id. Apps (and
//! menus, which show the chord next to their items) refer to commands by
//! id only, so every binding is rebindable from configuration: call
//! [`Shortcuts::bind`] with the strings from the app's `<app>.toml`.
//! [`Scope::Global`] chords are dispatched before the focused widget sees
//! the key, [`Scope::Focused`] chords only when the focused widget (and its
//! ancestors) did not use it. A chord triggers one command; binding a taken
//! chord is reported and refused.

use std::fmt;

use crate::widget::{Key, KeyPress, Mods};

/// A key plus exact modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub mods: Mods,
    pub key: Key,
}

/// When a binding is dispatched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Before the focused widget (Ctrl+Q, F1…).
    Global,
    /// After the focused widget declined the key.
    Focused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutError {
    /// The text is not a chord; the message says what is wrong.
    Parse { spec: String, why: String },
    /// The chord already triggers another command.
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
    /// Parse `"Ctrl+Shift+S"`, `"Alt+F4"`, `"Ctrl++"`, `"F2"`. Modifier and
    /// key names are case-insensitive; `Super`/`Logo`/`Meta` are the logo
    /// key.
    pub fn parse(spec: &str) -> Result<Chord, ShortcutError> {
        let err = |why: &str| ShortcutError::Parse {
            spec: spec.to_string(),
            why: why.to_string(),
        };
        let s = spec.trim();
        // "Ctrl++" ends in the key '+'.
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

    /// Does this key press trigger the chord? Modifiers must match exactly.
    pub fn matches(&self, k: &KeyPress) -> bool {
        self.key == k.key && self.mods == k.mods
    }
}

impl fmt::Display for Chord {
    /// Canonical text (`Ctrl+Alt+Shift+Super+Key`), shown in menus.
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

/// The per-window table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shortcuts {
    bindings: Vec<Binding>,
}

impl Shortcuts {
    /// Bind `spec` to `command`. A command can have several chords; a chord
    /// only one command. Re-binding the same pair is a no-op. Errors are
    /// returned to report (log, or show in the shortcut settings) — nothing
    /// is registered then.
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

    /// Remove every chord of a command (before rebinding it).
    pub fn unbind(&mut self, command: &str) {
        self.bindings.retain(|b| b.command != command);
    }

    /// Bind many `(command, chord)` pairs, e.g. from a config table; every
    /// failure is collected so all problems are reported at once.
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

    /// The command a key press triggers in `scope`.
    pub fn lookup(&self, k: &KeyPress, scope: Scope) -> Option<&str> {
        self.bindings
            .iter()
            .find(|b| b.scope == scope && b.chord.matches(k))
            .map(|b| b.command.as_str())
    }

    /// Whether `command` has any chord.
    pub fn is_bound(&self, command: &str) -> bool {
        self.bindings.iter().any(|b| b.command == command)
    }

    /// Whether `k` is one of `command`'s chords (any scope).
    pub fn triggers(&self, command: &str, k: &KeyPress) -> bool {
        self.bindings
            .iter()
            .any(|b| b.command == command && b.chord.matches(k))
    }

    /// Chord text of a command, for menus (`"Ctrl+S"`).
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
