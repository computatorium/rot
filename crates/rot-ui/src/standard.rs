//! The conventions every Rot application shares, in code: the standard
//! commands with their default chords, the `[keys]` table of each
//! `<app>.toml`, and the standard menu bar.
//!
//! A command's name is its id everywhere: the `[keys]` entry
//! (`quit = "Ctrl+Q"`), the [`crate::Event::Command`] it triggers and the
//! menu item that shows its chord. An app lists its own commands next to
//! [`STANDARD_KEYS`]; [`KeyMap::bindings`] validates the user's table against
//! both and [`bind_keys`] binds the result, returning every problem as a
//! `file: key: message` line for the app's status bar.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::dialog::{ButtonRole, DialogBody, DialogButton, DialogSpec};
use crate::shortcut::Scope;
use crate::ui::Ui;
use crate::widgets::{Menu, MenuBar, MenuItem};

/// One bindable command: name (= command id), default chord(s) separated
/// by `|` (empty = unbound) and dispatch scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyDef {
    pub name: &'static str,
    pub chord: &'static str,
    pub scope: Scope,
}

impl KeyDef {
    /// A command dispatched before the focused widget.
    pub const fn global(name: &'static str, chord: &'static str) -> KeyDef {
        KeyDef {
            name,
            chord,
            scope: Scope::Global,
        }
    }
    /// A command the focused widget may take first (editing keys).
    pub const fn focused(name: &'static str, chord: &'static str) -> KeyDef {
        KeyDef {
            name,
            chord,
            scope: Scope::Focused,
        }
    }
}

/// The commands every application has, with the Rot conventions
/// (docs/ARCHITECTURE.md "Keys"). Editing commands are focus-scoped so a
/// text field keeps Ctrl+C for its own selection.
pub const STANDARD_KEYS: &[KeyDef] = &[
    KeyDef::global("quit", "Ctrl+Q"),
    KeyDef::global("close", "Ctrl+W"),
    KeyDef::global("preferences", "Ctrl+,"),
    KeyDef::global("help", "F1"),
    KeyDef::global("find", "Ctrl+F"),
    KeyDef::global("refresh", "F5"),
    KeyDef::focused("rename", "F2"),
    KeyDef::focused("copy", "Ctrl+C"),
    KeyDef::focused("cut", "Ctrl+X"),
    KeyDef::focused("paste", "Ctrl+V"),
    KeyDef::focused("undo", "Ctrl+Z"),
    KeyDef::focused("redo", "Ctrl+Shift+Z|Ctrl+Y"),
    KeyDef::focused("select_all", "Ctrl+A"),
];

/// The `[keys]` table of an `<app>.toml`: command name → chords (`"Ctrl+S"`,
/// several separated by `|`, `""` to unbind). Only the entries the user
/// changes need to be present; the rest keep their defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct KeyMap(pub BTreeMap<String, String>);

/// The chords of [`STANDARD_KEYS`] entry `name`, parsed once for the
/// process: text widgets ask on every key press.
pub(crate) fn default_chords(name: &str) -> impl Iterator<Item = crate::shortcut::Chord> + '_ {
    static PARSED: std::sync::OnceLock<Vec<(&'static str, crate::shortcut::Chord)>> =
        std::sync::OnceLock::new();
    PARSED
        .get_or_init(|| {
            STANDARD_KEYS
                .iter()
                .flat_map(|d| d.chord.split('|').map(move |c| (d.name, c)))
                .filter_map(|(n, c)| Some((n, crate::shortcut::Chord::parse(c).ok()?)))
                .collect()
        })
        .iter()
        .filter(move |(n, _)| *n == name)
        .map(|(_, c)| *c)
}

impl KeyMap {
    /// The effective `(command, chord, scope)` list: [`STANDARD_KEYS`], then
    /// `app` (an app entry with a standard name replaces it), with the
    /// user's table applied. Unknown names are errors (`keys.<name>: …`).
    pub fn bindings(&self, app: &[KeyDef]) -> (Vec<(String, String, Scope)>, Vec<String>) {
        let mut defs: Vec<KeyDef> = STANDARD_KEYS
            .iter()
            .filter(|s| !app.iter().any(|a| a.name == s.name))
            .copied()
            .collect();
        defs.extend_from_slice(app);
        let mut errors = Vec::new();
        for name in self.0.keys() {
            if !defs.iter().any(|d| d.name == name) {
                errors.push(format!("keys.{name}: unknown command"));
            }
        }
        let mut out = Vec::new();
        for d in defs {
            let chords = self.0.get(d.name).map_or(d.chord, String::as_str);
            for c in chords.split('|').map(str::trim).filter(|c| !c.is_empty()) {
                out.push((d.name.to_string(), c.to_string(), d.scope));
            }
        }
        (out, errors)
    }
}

/// Bind the standard and app commands with the user's `[keys]` on `ui`
/// (replacing earlier bindings of those commands: call it again after a
/// config reload). Returns every problem (unknown names, unparsable
/// chords, conflicts) as `keys.<name>: message` lines; the rest is bound.
pub fn bind_keys(ui: &mut Ui, map: &KeyMap, app: &[KeyDef]) -> Vec<String> {
    let (bindings, mut errors) = map.bindings(app);
    let sc = ui.shortcuts_mut();
    for (name, _, _) in &bindings {
        sc.unbind(name);
    }
    for (name, chord, scope) in &bindings {
        if let Err(e) = sc.bind(name, chord, *scope) {
            errors.push(format!("keys.{name}: {e}"));
        }
    }
    errors
}

/// Load a component's configuration the Rot way: a valid file wins; an
/// invalid one keeps `last` (the last good value, or the defaults at
/// start) and returns its problem as one `file: key: message` line for the
/// status bar (windowless components send it as a notification). Use it at
/// start and from [`crate::App::config_changed`].
// ROT-GAP(ui-config-io): the file is read on the UI thread (a few hundred
// bytes at start and on a watcher event); Settings also reads its config
// layers before the first frame.
pub fn load_config<C: Default>(
    load: impl FnOnce() -> anyhow::Result<C>,
    last: Option<C>,
) -> (C, Option<String>) {
    match load() {
        Ok(c) => (c, None),
        Err(e) => (last.unwrap_or_default(), Some(format!("{e:#}"))),
    }
}

/// Help › Help: the application's usage text (keys, files) in a modeless
/// dialog with one Close button.
pub fn help_dialog(app: &str, text: &str) -> DialogSpec {
    DialogSpec::new(format!("{app} help"), DialogBody::Text(text.to_string()))
        .modal(false)
        .button(DialogButton::new(0, "Close", ButtonRole::Cancel))
}

/// Help › About: name, version and one sentence.
pub fn about_dialog(name: &str, version: &str, what: &str) -> DialogSpec {
    DialogSpec::new(
        format!("About {name}"),
        DialogBody::Text(format!(
            "{name} {version}\n\n{what}\n\nPart of Rot. Configuration lives in ~/.config/rot/."
        )),
    )
    .button(DialogButton::new(0, "Close", ButtonRole::Cancel))
}

/// What an app puts into the standard menu bar. Every list may be empty.
#[derive(Default)]
pub struct MenuSpec {
    /// File items before Close and Quit.
    pub file: Vec<MenuItem>,
    /// Edit items before Preferences (Undo/Cut/Copy… as the app supports).
    pub edit: Vec<MenuItem>,
    /// View items.
    pub view: Vec<MenuItem>,
    /// App menus between View and Help, `(title with & mnemonic, items)`.
    pub menus: Vec<(String, Vec<MenuItem>)>,
    /// Help items before About.
    pub help: Vec<MenuItem>,
    /// Leave out Edit › Preferences (an app without preferences).
    pub no_preferences: bool,
}

/// The standard menu bar: File (… Close, Quit), Edit (… Preferences),
/// View, the app's menus, Help (Help, … About). Items carry their
/// command names; chords come from the shortcut registry.
pub fn standard_menu_bar(spec: MenuSpec) -> MenuBar {
    let with_sep = |mut v: Vec<MenuItem>, tail: Vec<MenuItem>| {
        if !v.is_empty() && !tail.is_empty() {
            v.push(MenuItem::separator());
        }
        v.extend(tail);
        v
    };
    let file = with_sep(
        spec.file,
        vec![
            MenuItem::new("&Close", "close"),
            MenuItem::new("&Quit", "quit"),
        ],
    );
    let prefs = if spec.no_preferences {
        Vec::new()
    } else {
        vec![MenuItem::new("&Preferences", "preferences")]
    };
    let edit = with_sep(spec.edit, prefs);
    let help = with_sep(
        vec![MenuItem::new("&Help", "help")],
        with_sep(spec.help, vec![MenuItem::new("&About", "about")]),
    );
    let mut menus = vec![("&File".to_string(), Menu::new(file))];
    if !edit.is_empty() {
        menus.push(("&Edit".to_string(), Menu::new(edit)));
    }
    if !spec.view.is_empty() {
        menus.push(("&View".to_string(), Menu::new(spec.view)));
    }
    for (title, items) in spec.menus {
        menus.push((title, Menu::new(items)));
    }
    menus.push(("&Help".to_string(), Menu::new(help)));
    MenuBar::new(menus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::{Event, Key, KeyPress, Mods};

    const APP: &[KeyDef] = &[
        KeyDef::global("processes", "Ctrl+1"),
        KeyDef::global("refresh", "Ctrl+R"),
    ];

    #[test]
    fn standard_and_app_keys_bind_and_report_problems() {
        let mut ui = Ui::new(&crate::theme::builtin_tokens());
        let mut m = KeyMap::default();
        m.0.insert("quit".into(), "Ctrl+Shift+Q".into());
        m.0.insert("help".into(), String::new());
        m.0.insert("frobnicate".into(), "Ctrl+K".into());
        m.0.insert("find".into(), "Ctrl+1".into());
        let errs = bind_keys(&mut ui, &m, APP);
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(errs[0].starts_with("keys.frobnicate: unknown command"));
        assert!(errs[1].contains("Ctrl+1"), "{errs:?}");
        let sc = ui.shortcuts();
        assert_eq!(sc.chord_for("quit").as_deref(), Some("Ctrl+Shift+Q"));
        assert_eq!(sc.chord_for("help"), None, "unbound");
        assert_eq!(
            sc.chord_for("refresh").as_deref(),
            Some("Ctrl+R"),
            "app wins"
        );
        assert_eq!(sc.chord_for("redo").as_deref(), Some("Ctrl+Shift+Z"));
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        ui.key(KeyPress::new(Key::Char('y')).with_mods(ctrl));
        assert_eq!(ui.next_event(), Some(Event::Command("redo".into())));
        // Rebinding after a reload replaces, not conflicts.
        assert!(bind_keys(&mut ui, &KeyMap::default(), APP).is_empty());
    }

    #[test]
    fn menu_bar_has_the_standard_shape() {
        let bar = standard_menu_bar(MenuSpec {
            view: vec![MenuItem::new("&Refresh", "refresh")],
            ..MenuSpec::default()
        });
        let titles: Vec<&str> = bar.titles().collect();
        assert_eq!(titles, ["&File", "&Edit", "&View", "&Help"]);
    }
}
