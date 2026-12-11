use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavKey {
    Up,
    Down,
    Home,
    End,
    Left,
    Right,
    Enter,
    Escape,
    Char(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavOut {
    None,

    Moved,
    OpenSub(usize),
    Activate(usize),

    Close,

    Navigate(i8),
}

pub(super) struct NavRow {
    selectable: bool,
    submenu: bool,
    mnemonic: Option<char>,
    initial: Option<char>,
}

pub struct MenuNav {
    rows: Vec<NavRow>,
    pub sel: Option<usize>,

    nested: bool,

    bar: bool,
}

impl MenuNav {
    pub fn new(menu: &Menu, nested: bool, bar: bool) -> MenuNav {
        let rows = menu
            .items
            .iter()
            .map(|i| {
                let (text, m) = split_mnemonic(&i.label);
                NavRow {
                    selectable: i.selectable(),
                    submenu: matches!(i.kind, ItemKind::Submenu(_)),
                    mnemonic: m.map(|(_, c)| lower(c)),
                    initial: text.chars().next().map(lower),
                }
            })
            .collect();
        MenuNav {
            rows,
            sel: None,
            nested,
            bar,
        }
    }

    pub fn select_first(&mut self) -> bool {
        let first = self.rows.iter().position(|r| r.selectable);
        std::mem::replace(&mut self.sel, first) != first
    }

    pub(super) fn step(&self, forward: bool) -> Option<usize> {
        let n = self.rows.len();
        if n == 0 {
            return None;
        }
        let start = match (self.sel, forward) {
            (Some(s), _) => s,
            (None, true) => n - 1,
            (None, false) => 0,
        };
        (1..=n)
            .map(|d| {
                if forward {
                    (start + d) % n
                } else {
                    (start + n - d % n) % n
                }
            })
            .find(|i| self.rows.get(*i).is_some_and(|r| r.selectable))
    }

    pub(super) fn enter(&self) -> NavOut {
        match self.sel {
            Some(i) if self.rows.get(i).is_some_and(|r| r.submenu) => NavOut::OpenSub(i),
            Some(i) => NavOut::Activate(i),
            None => NavOut::None,
        }
    }

    pub fn key(&mut self, k: NavKey) -> NavOut {
        match k {
            NavKey::Down | NavKey::Up => match self.step(k == NavKey::Down) {
                Some(i) => {
                    self.sel = Some(i);
                    NavOut::Moved
                }
                None => NavOut::None,
            },
            NavKey::Home => {
                self.select_first();
                NavOut::Moved
            }
            NavKey::End => {
                self.sel = self.rows.iter().rposition(|r| r.selectable);
                NavOut::Moved
            }
            NavKey::Right => match self.sel {
                Some(i) if self.rows.get(i).is_some_and(|r| r.submenu) => NavOut::OpenSub(i),
                _ if self.bar => NavOut::Navigate(1),
                _ => NavOut::None,
            },
            NavKey::Left if self.nested => NavOut::Close,
            NavKey::Left if self.bar => NavOut::Navigate(-1),
            NavKey::Left => NavOut::None,
            NavKey::Enter => self.enter(),
            NavKey::Escape => NavOut::Close,
            NavKey::Char(c) => {
                let c = lower(c);
                let matching = |key: fn(&NavRow) -> Option<char>| -> Vec<usize> {
                    self.rows
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| r.selectable && key(r) == Some(c))
                        .map(|(i, _)| i)
                        .collect()
                };
                let by_mnemonic = matching(|r| r.mnemonic);
                let by_initial = matching(|r| r.initial);
                let (cands, activates) = if by_mnemonic.is_empty() {
                    (by_initial, false)
                } else {
                    (by_mnemonic, true)
                };
                if cands.is_empty() {
                    return NavOut::None;
                }

                let cur = self.sel.unwrap_or(usize::MAX);
                let next = cands
                    .iter()
                    .copied()
                    .find(|i| cur == usize::MAX || *i > cur)
                    .or_else(|| cands.first().copied());
                self.sel = next;
                if activates && cands.len() == 1 {
                    self.enter()
                } else {
                    NavOut::Moved
                }
            }
        }
    }
}

pub(super) fn nav_key(k: &KeyPress) -> Option<NavKey> {
    if k.mods.ctrl || k.mods.logo {
        return None;
    }
    Some(match k.key {
        Key::Up => NavKey::Up,
        Key::Down => NavKey::Down,
        Key::Home => NavKey::Home,
        Key::End => NavKey::End,
        Key::Left => NavKey::Left,
        Key::Right => NavKey::Right,
        Key::Enter | Key::Space => NavKey::Enter,
        Key::Escape => NavKey::Escape,
        Key::Char(c) if !k.mods.alt => NavKey::Char(c),
        _ => return None,
    })
}
