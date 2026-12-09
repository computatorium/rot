use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordKey {
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Space,
    Menu,

    F(u8),

    Char(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
    pub key: ChordKey,
}

fn parse_key(t: &str) -> Option<ChordKey> {
    let l = t.to_lowercase();
    Some(match l.as_str() {
        "esc" | "escape" => ChordKey::Escape,
        "enter" | "return" => ChordKey::Enter,
        "tab" => ChordKey::Tab,
        "backspace" => ChordKey::Backspace,
        "delete" | "del" => ChordKey::Delete,
        "insert" | "ins" => ChordKey::Insert,
        "left" => ChordKey::Left,
        "right" => ChordKey::Right,
        "up" => ChordKey::Up,
        "down" => ChordKey::Down,
        "home" => ChordKey::Home,
        "end" => ChordKey::End,
        "pageup" | "pgup" => ChordKey::PageUp,
        "pagedown" | "pgdn" | "pgdown" => ChordKey::PageDown,
        "space" => ChordKey::Space,
        "menu" => ChordKey::Menu,
        _ => {
            if let Some(n) = l.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                return (1..=24).contains(&n).then_some(ChordKey::F(n));
            }
            let mut cs = l.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) if !c.is_control() && !c.is_whitespace() => ChordKey::Char(c),
                _ => return None,
            }
        }
    })
}

impl Chord {
    pub fn parse(spec: &str) -> Result<Chord, String> {
        let s = spec.trim();

        let (mods_part, key_part) = if let Some(head) = s.strip_suffix("++") {
            (head, "+")
        } else if s == "+" {
            ("", "+")
        } else {
            s.rsplit_once('+').unwrap_or(("", s))
        };
        let mut c = Chord {
            ctrl: false,
            alt: false,
            shift: false,
            logo: false,
            key: ChordKey::Space,
        };
        for m in mods_part.split('+').filter(|m| !m.is_empty()) {
            let slot = match m.trim().to_lowercase().as_str() {
                "ctrl" | "control" => &mut c.ctrl,
                "alt" => &mut c.alt,
                "shift" => &mut c.shift,
                "super" | "logo" | "meta" | "win" => &mut c.logo,
                other => return Err(format!("unknown modifier {other:?}")),
            };
            if *slot {
                return Err("a modifier is repeated".into());
            }
            *slot = true;
        }
        if key_part.is_empty() {
            return Err("no key".into());
        }
        c.key = parse_key(key_part.trim()).ok_or("unknown key")?;
        Ok(c)
    }

    pub fn parse_list(spec: &str) -> Result<Vec<Chord>, String> {
        spec.split('|')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(Chord::parse)
            .collect()
    }
}

impl fmt::Display for ChordKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChordKey::Escape => f.write_str("Esc"),
            ChordKey::Enter => f.write_str("Enter"),
            ChordKey::Tab => f.write_str("Tab"),
            ChordKey::Backspace => f.write_str("Backspace"),
            ChordKey::Delete => f.write_str("Delete"),
            ChordKey::Insert => f.write_str("Insert"),
            ChordKey::Left => f.write_str("Left"),
            ChordKey::Right => f.write_str("Right"),
            ChordKey::Up => f.write_str("Up"),
            ChordKey::Down => f.write_str("Down"),
            ChordKey::Home => f.write_str("Home"),
            ChordKey::End => f.write_str("End"),
            ChordKey::PageUp => f.write_str("PageUp"),
            ChordKey::PageDown => f.write_str("PageDown"),
            ChordKey::Space => f.write_str("Space"),
            ChordKey::Menu => f.write_str("Menu"),
            ChordKey::F(n) => write!(f, "F{n}"),
            ChordKey::Char(c) => c.to_uppercase().try_for_each(|u| write!(f, "{u}")),
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
            (self.logo, "Super+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        write!(f, "{}", self.key)
    }
}
