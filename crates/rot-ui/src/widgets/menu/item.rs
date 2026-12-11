use super::*;

#[derive(Clone, Debug, PartialEq)]
pub enum ItemKind {
    Action,

    Check,

    Radio(u16),
    Separator,
    Submenu(Menu),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,

    pub command: String,

    pub accel: Option<String>,
    pub kind: ItemKind,
    pub checked: bool,
    pub enabled: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, command: impl Into<String>) -> MenuItem {
        MenuItem {
            label: label.into(),
            command: command.into(),
            accel: None,
            kind: ItemKind::Action,
            checked: false,
            enabled: true,
        }
    }
    pub fn separator() -> MenuItem {
        MenuItem {
            kind: ItemKind::Separator,
            ..MenuItem::new("", "")
        }
    }
    pub fn submenu(label: impl Into<String>, menu: Menu) -> MenuItem {
        MenuItem {
            kind: ItemKind::Submenu(menu),
            ..MenuItem::new(label, "")
        }
    }
    pub fn submenu_id(label: impl Into<String>, id: impl Into<String>, menu: Menu) -> MenuItem {
        MenuItem {
            kind: ItemKind::Submenu(menu),
            ..MenuItem::new(label, id)
        }
    }
    pub fn accel(mut self, a: impl Into<String>) -> MenuItem {
        self.accel = Some(a.into());
        self
    }
    pub fn checkable(mut self, checked: bool) -> MenuItem {
        self.kind = ItemKind::Check;
        self.checked = checked;
        self
    }
    pub fn radio(mut self, group: u16, checked: bool) -> MenuItem {
        self.kind = ItemKind::Radio(group);
        self.checked = checked;
        self
    }
    pub fn disabled(mut self) -> MenuItem {
        self.enabled = false;
        self
    }
    pub(super) fn selectable(&self) -> bool {
        self.enabled && self.kind != ItemKind::Separator
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
}

impl Menu {
    pub fn new(items: Vec<MenuItem>) -> Menu {
        Menu { items }
    }

    pub fn item(&self, path: &[usize]) -> Option<&MenuItem> {
        let (first, rest) = path.split_first()?;
        let it = self.items.get(*first)?;
        if rest.is_empty() {
            return Some(it);
        }
        match &it.kind {
            ItemKind::Submenu(m) => m.item(rest),
            _ => None,
        }
    }

    pub fn activate(&mut self, path: &[usize]) -> Option<String> {
        let (first, rest) = path.split_first()?;
        if !rest.is_empty() {
            return match &mut self.items.get_mut(*first)?.kind {
                ItemKind::Submenu(m) => m.activate(rest),
                _ => None,
            };
        }
        let kind = self.items.get(*first)?.clone();
        if !kind.selectable() || matches!(kind.kind, ItemKind::Submenu(_)) {
            return None;
        }
        match kind.kind {
            ItemKind::Check => {
                if let Some(it) = self.items.get_mut(*first) {
                    it.checked = !kind.checked;
                }
            }
            ItemKind::Radio(g) => {
                for (i, it) in self.items.iter_mut().enumerate() {
                    if it.kind == ItemKind::Radio(g) {
                        it.checked = i == *first;
                    }
                }
            }
            _ => {}
        }
        Some(kind.command)
    }

    pub(super) fn each_mut(&mut self, f: &mut impl FnMut(&mut MenuItem)) {
        for it in &mut self.items {
            f(it);
            if let ItemKind::Submenu(m) = &mut it.kind {
                m.each_mut(f);
            }
        }
    }

    pub fn set_checked(&mut self, command: &str, checked: bool) -> bool {
        let mut changed = false;
        self.each_mut(&mut |it| {
            if it.command == command
                && matches!(it.kind, ItemKind::Check | ItemKind::Radio(_))
                && it.checked != checked
            {
                it.checked = checked;
                changed = true;
            }
        });
        changed
    }

    pub fn set_enabled(&mut self, command: &str, enabled: bool) -> bool {
        let mut changed = false;
        self.each_mut(&mut |it| {
            if it.command == command && it.enabled != enabled {
                it.enabled = enabled;
                changed = true;
            }
        });
        changed
    }

    pub fn is_checked(&self, command: &str) -> Option<bool> {
        for it in &self.items {
            if it.command == command && matches!(it.kind, ItemKind::Check | ItemKind::Radio(_)) {
                return Some(it.checked);
            }
            if let ItemKind::Submenu(m) = &it.kind
                && let Some(c) = m.is_checked(command)
            {
                return Some(c);
            }
        }
        None
    }

    pub fn set_submenu(&mut self, command: &str, menu: Menu) -> bool {
        let mut changed = false;
        self.each_mut(&mut |it| {
            if it.command == command && matches!(it.kind, ItemKind::Submenu(_)) {
                it.kind = ItemKind::Submenu(menu.clone());
                changed = true;
            }
        });
        changed
    }

    pub fn auto_mnemonics(&mut self) {
        let mut labels: Vec<&mut String> = self
            .items
            .iter_mut()
            .filter(|i| i.kind != ItemKind::Separator)
            .map(|i| &mut i.label)
            .collect();
        assign_mnemonics(&mut labels);
        for it in &mut self.items {
            if let ItemKind::Submenu(m) = &mut it.kind
                && it.command.is_empty()
            {
                m.auto_mnemonics();
            }
        }
    }

    pub fn sections(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for it in &self.items {
            match &it.kind {
                ItemKind::Separator => {}
                ItemKind::Submenu(m) => out.extend(m.sections()),
                _ if !it.command.is_empty() => {
                    out.push((split_mnemonic(&it.label).0, it.command.clone()));
                }
                _ => {}
            }
        }
        out
    }

    pub fn with_accels(&self, s: &Shortcuts) -> Menu {
        let mut m = self.clone();
        m.each_mut(&mut |it| {
            if it.accel.is_none() && !it.command.is_empty() {
                it.accel = s.chord_for(&it.command);
            }
        });
        m
    }
}
