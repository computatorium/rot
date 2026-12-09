use std::collections::BTreeMap;

use rot_core::config::{self, Diagnostic, LayerTexts, Loaded, Migrations};
use rot_core::schema::{self, Schema};
use serde::Deserialize;

use crate::dialog::{ButtonRole, DialogBody, DialogButton, DialogSpec};
use crate::shortcut::Scope;
use crate::ui::Ui;
use crate::widgets::{Menu, MenuBar, MenuItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyDef {
    pub name: &'static str,
    pub chord: &'static str,
    pub scope: Scope,
}

impl KeyDef {
    pub const fn global(name: &'static str, chord: &'static str) -> KeyDef {
        KeyDef {
            name,
            chord,
            scope: Scope::Global,
        }
    }

    pub const fn focused(name: &'static str, chord: &'static str) -> KeyDef {
        KeyDef {
            name,
            chord,
            scope: Scope::Focused,
        }
    }
}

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

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct KeyMap(pub BTreeMap<String, String>);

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

pub fn load_config<C: Default>(
    load: impl FnOnce() -> anyhow::Result<C>,
    last: Option<C>,
) -> (C, Option<String>) {
    match load() {
        Ok(c) => (c, None),
        Err(e) => (last.unwrap_or_default(), Some(format!("{e:#}"))),
    }
}

pub(crate) fn scope_of(s: schema::Scope) -> Scope {
    match s {
        schema::Scope::Global => Scope::Global,
        schema::Scope::Focused => Scope::Focused,
    }
}

pub fn bind_commands(ui: &mut Ui, schema: &Schema, keys: &KeyMap) -> Vec<Diagnostic> {
    let mut problems = Vec::new();
    for name in keys.0.keys() {
        if schema.command(name).is_none() {
            problems.push(Diagnostic {
                file: None,
                key: format!("keys.{name}"),
                message: "unknown command".into(),
            });
        }
    }
    let sc = ui.shortcuts_mut();
    for c in schema.commands() {
        sc.unbind(&c.name);
    }
    for c in schema.commands() {
        let chords = keys.0.get(&c.name).unwrap_or(&c.chord);
        let scope = scope_of(c.scope);
        for chord in chords.split('|').map(str::trim).filter(|x| !x.is_empty()) {
            if let Err(e) = sc.bind(&c.name, chord, scope) {
                problems.push(Diagnostic {
                    file: None,
                    key: format!("keys.{}", c.name),
                    message: e.to_string(),
                });
            }
        }
    }
    problems
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Argv {
    pub preferences: Option<Option<String>>,
    pub rest: Vec<String>,
}

pub fn argv(args: impl IntoIterator<Item = String>) -> Argv {
    let mut out = Argv::default();
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        if a == "--preferences" {
            out.preferences = Some(it.next_if(|n| !n.starts_with('-')));
        } else if let Some(k) = a.strip_prefix("--preferences=") {
            out.preferences = Some(Some(k.to_string()));
        } else {
            out.rest.push(a);
        }
    }
    out
}

pub struct Config<T> {
    schema: Schema,
    migrations: Migrations<'static>,
    read: std::thread::JoinHandle<LayerTexts>,
    value: std::marker::PhantomData<fn() -> T>,
}

impl<T: serde::de::DeserializeOwned + Default> Config<T> {
    pub fn start(schema: Schema, migrations: Migrations<'static>) -> Config<T> {
        let component = schema.component().to_string();
        Config {
            schema,
            migrations,
            read: std::thread::spawn(move || config::read_layers(&component)),
            value: std::marker::PhantomData,
        }
    }

    pub fn wait(self) -> (Loaded<T>, Schema) {
        let texts = self.read.join().unwrap_or_else(|_| LayerTexts {
            component: self.schema.component().to_string(),
            layers: Vec::new(),
            problems: vec![Diagnostic {
                file: None,
                key: String::new(),
                message: "the configuration reader failed".into(),
            }],
        });
        (texts.parse(&self.schema, self.migrations), self.schema)
    }
}

pub fn help_dialog(app: &str, text: &str) -> DialogSpec {
    DialogSpec::new(format!("{app} help"), DialogBody::Text(text.to_string()))
        .modal(false)
        .button(DialogButton::new(0, "Close", ButtonRole::Cancel))
}

pub fn about_dialog(name: &str, version: &str, what: &str) -> DialogSpec {
    DialogSpec::new(
        format!("About {name}"),
        DialogBody::Text(format!(
            "{name} {version}\n\n{what}\n\nPart of Rot. Configuration lives in ~/.config/rot/."
        )),
    )
    .button(DialogButton::new(0, "Close", ButtonRole::Cancel))
}

#[derive(Default)]
pub struct MenuSpec {
    pub file: Vec<MenuItem>,

    pub edit: Vec<MenuItem>,

    pub view: Vec<MenuItem>,

    pub menus: Vec<(String, Vec<MenuItem>)>,

    pub help: Vec<MenuItem>,

    pub no_preferences: bool,
}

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
