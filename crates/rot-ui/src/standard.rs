use std::collections::BTreeMap;
use std::ffi::OsString;

use rot_base::Named;
use rot_core::config::{self, Diagnostic, LayerTexts, Loaded, Migrations};
use rot_core::schema::{self, Schema};
use serde::Deserialize;

use crate::shortcut::Scope;
use crate::ui::Ui;
use crate::widgets::{Menu, MenuBar, MenuItem};

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct KeyMap(pub BTreeMap<String, String>);

pub(crate) fn default_chords(name: &str) -> impl Iterator<Item = crate::shortcut::Chord> + '_ {
    static PARSED: std::sync::OnceLock<Vec<(String, crate::shortcut::Chord)>> =
        std::sync::OnceLock::new();
    PARSED
        .get_or_init(|| {
            schema::builtin("standard")
                .map(|s| {
                    s.commands()
                        .iter()
                        .flat_map(|d| {
                            d.chord.split('|').filter_map(|c| {
                                Some((d.name.clone(), crate::shortcut::Chord::parse(c).ok()?))
                            })
                        })
                        .collect()
                })
                .unwrap_or_default()
        })
        .iter()
        .filter(move |(n, _)| n == name)
        .map(|(_, c)| *c)
}

pub(crate) fn scope_of(s: schema::Scope) -> Scope {
    match s {
        schema::Scope::Global => Scope::Global,
        schema::Scope::Focused => Scope::Focused,
    }
}

pub struct Commands(Vec<&'static str>);

impl Commands {
    pub fn of<C: Named>() -> Commands {
        Commands(Vec::new()).and::<C>()
    }

    pub fn and<C: Named>(mut self) -> Commands {
        self.0.extend(C::ALL.iter().map(|c| c.name()));
        self
    }

    fn has(&self, name: &str) -> bool {
        self.0.contains(&name)
    }
}

fn included(name: &str, command: &str) -> bool {
    schema::builtin(name).is_some_and(|s| s.command(command).is_some())
}

fn offered(handled: Option<&Commands>, command: &str) -> bool {
    handled.is_none_or(|h| h.has(command) || !included("platform", command))
}

fn unhandled(schema: &Schema, handled: &Commands) -> Vec<Diagnostic> {
    schema
        .commands()
        .iter()
        .filter(|c| {
            !handled.has(&c.name) && !included("standard", &c.name) && !included("platform", &c.name)
        })
        .map(|c| Diagnostic {
            file: None,
            key: format!("command {}", c.name),
            message: "the application has no handler for it".into(),
        })
        .collect()
}

fn bind_commands(
    ui: &mut Ui,
    schema: &Schema,
    keys: &KeyMap,
    handled: Option<&Commands>,
) -> Vec<Diagnostic> {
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
    for c in schema
        .commands()
        .iter()
        .filter(|c| offered(handled, &c.name))
    {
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
    pub rest: Vec<OsString>,
}

impl Argv {
    pub fn text(&self) -> Vec<String> {
        self.rest
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }
}

pub fn argv(args: impl IntoIterator<Item = OsString>) -> Argv {
    let mut out = Argv::default();
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        let text = a.to_str();
        if matches!(text, Some("--version" | "-V")) {
            let exe = std::env::current_exe().ok();
            let name = exe
                .as_deref()
                .and_then(|p| p.file_name())
                .map_or_else(|| "rot".into(), |n| n.to_string_lossy());
            println!("{name} {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        } else if text == Some("--preferences") {
            let key = it.next_if(|n| n.to_str().is_some_and(|n| !n.starts_with('-')));
            out.preferences = Some(key.and_then(|k| k.into_string().ok()));
        } else if let Some(k) = text.and_then(|t| t.strip_prefix("--preferences=")) {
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
    pub fn start(source: &str, migrations: Migrations<'static>) -> anyhow::Result<Config<T>> {
        let schema = Schema::parse(source).map_err(anyhow::Error::from)?;
        let component = schema.component().to_string();
        Ok(Config {
            schema,
            migrations,
            read: std::thread::spawn(move || config::read_layers(&component)),
            value: std::marker::PhantomData,
        })
    }

    pub fn wait(self) -> (Loaded<T>, Component) {
        let texts = self.read.join().unwrap_or_else(|_| LayerTexts {
            component: self.schema.component().to_string(),
            layers: Vec::new(),
            problems: vec![Diagnostic {
                file: None,
                key: String::new(),
                message: "the configuration reader failed".into(),
            }],
        });
        let component = Component {
            schema: self.schema,
            migrations: self.migrations,
        };
        (component.reload(&texts), component)
    }
}

pub fn load_blocking<T: serde::de::DeserializeOwned + Default>(
    source: &str,
    migrations: Migrations<'static>,
) -> anyhow::Result<Loaded<T>> {
    let schema = Schema::parse(source).map_err(anyhow::Error::from)?;
    Ok(config::load_component(&schema, migrations))
}

#[derive(Clone)]
pub struct Component {
    schema: Schema,
    migrations: Migrations<'static>,
}

impl Component {
    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    pub fn owns(&self, texts: &LayerTexts) -> bool {
        texts.component == self.schema.component()
    }

    pub fn reload<T: serde::de::DeserializeOwned + Default>(
        &self,
        texts: &LayerTexts,
    ) -> Loaded<T> {
        texts.parse(&self.schema, self.migrations)
    }

    pub fn bind(&self, ui: &mut Ui, keys: &KeyMap) -> Vec<Diagnostic> {
        bind_commands(ui, &self.schema, keys, None)
    }

    pub fn bind_handled(&self, ui: &mut Ui, keys: &KeyMap, handled: &Commands) -> Vec<Diagnostic> {
        let mut problems = unhandled(&self.schema, handled);
        problems.extend(bind_commands(ui, &self.schema, keys, Some(handled)));
        problems
    }

    pub fn unhandled(&self, handled: &Commands) -> Vec<Diagnostic> {
        unhandled(&self.schema, handled)
    }

    pub fn set(&self, path: &str, text: &str) -> anyhow::Result<()> {
        self.set_value(path, self.schema.value_from_text(path, text))
    }

    pub fn set_value(&self, path: &str, value: toml::Value) -> anyhow::Result<()> {
        let file = config::user_file(self.schema.component())?;
        config::set_key(
            &file,
            path,
            value,
            self.schema.version(),
            &config::schema_validator(&self.schema, self.migrations),
        )
    }

    pub fn handle_help(
        &self,
        ui: &mut Ui,
        bar: crate::widget::Id<MenuBar>,
        about: &crate::About,
        command: &str,
    ) -> bool {
        match command {
            "help" => {
                let spec = ui.get(bar).map(|b| {
                    crate::keys_window::shortcuts_dialog(
                        about.name,
                        b,
                        &self.schema,
                        ui.shortcuts(),
                    )
                });
                if let Some(spec) = spec {
                    ui.open_dialog(spec);
                }
                true
            }
            "about" => {
                ui.open_dialog(crate::about::about_dialog(about));
                true
            }
            _ => false,
        }
    }

    pub fn open_preferences(&self, ui: &mut Ui, focus: Option<&str>) -> Option<String> {
        match config::user_file(self.schema.component()) {
            Ok(file) => {
                ui.open_dialog(crate::prefs::preferences_dialog(
                    &self.schema,
                    &file,
                    self.migrations,
                    focus,
                ));
                None
            }
            Err(e) => Some(format!("{e:#}")),
        }
    }
}

pub struct Standard<'a> {
    pub component: &'a Component,
    pub keys: &'a KeyMap,
    pub menu: crate::widget::Id<MenuBar>,
    pub about: crate::About,
}

pub trait Configured: crate::StatusReport {
    fn standard(&self) -> Standard<'_>;

    fn commands(&self) -> Option<Commands> {
        None
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &LayerTexts);

    fn bind_keys(&mut self, ui: &mut Ui) {
        let handled = self.commands();
        let std = self.standard();
        let problems = match handled {
            Some(h) => std.component.bind_handled(ui, std.keys, &h),
            None => std.component.bind(ui, std.keys),
        };
        if let Some(msg) = problem_line(&problems) {
            self.problem(ui, msg);
        }
    }

    fn preferences(&mut self, ui: &mut Ui, focus: Option<&str>) {
        if let Some(e) = self.standard().component.open_preferences(ui, focus) {
            self.problem(ui, e);
        }
    }

    fn reconfigure(&mut self, ui: &mut Ui, texts: LayerTexts) {
        if self.standard().component.owns(&texts) {
            self.apply_config(ui, &texts);
        }
    }

    fn handle_standard(&mut self, ui: &mut Ui, command: &str) -> bool {
        if command == "preferences" {
            self.preferences(ui, None);
            return true;
        }
        let std = self.standard();
        std.component.handle_help(ui, std.menu, &std.about, command)
    }
}

pub fn problem_line(problems: &[Diagnostic]) -> Option<String> {
    if problems.is_empty() {
        return None;
    }
    Some(
        problems
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; "),
    )
}

#[derive(Default)]
pub struct MenuSpec {
    pub file: Vec<MenuItem>,

    pub edit: Vec<MenuItem>,

    pub view: Vec<MenuItem>,

    pub menus: Vec<(String, Vec<MenuItem>)>,

    pub help: Vec<MenuItem>,

    pub zoom: bool,

    pub fullscreen: bool,

    pub close: Option<&'static str>,

    pub toolbar: Option<bool>,
}

pub fn standard_menu_bar(spec: MenuSpec) -> MenuBar {
    let with_sep = |mut v: Vec<MenuItem>, tail: Vec<MenuItem>| {
        if !v.is_empty() && !tail.is_empty() {
            v.push(MenuItem::separator());
        }
        v.extend(tail);
        v
    };
    let mut ending = Vec::new();
    if let Some(label) = spec.close {
        ending.push(MenuItem::new(label, "close"));
    }
    ending.push(MenuItem::new("Quit", "quit"));
    let file = with_sep(spec.file, ending);
    let prefs = vec![MenuItem::new("Preferences", "preferences")];
    let edit = with_sep(spec.edit, prefs);
    let help = with_sep(
        vec![MenuItem::new("Keyboard shortcuts", "help")],
        with_sep(spec.help, vec![MenuItem::new("About", "about")]),
    );
    let mut view = spec.view;
    if let Some(shown) = spec.toolbar {
        view.push(MenuItem::new("Show toolbar", "toolbar").checkable(shown));
    }
    if spec.zoom {
        if !view.is_empty() {
            view.push(MenuItem::separator());
        }
        view.push(MenuItem::new("Zoom in", "zoom_in"));
        view.push(MenuItem::new("Zoom out", "zoom_out"));
        view.push(MenuItem::new("Reset zoom", "zoom_reset"));
    }
    if spec.fullscreen {
        if !view.is_empty() {
            view.push(MenuItem::separator());
        }
        view.push(MenuItem::new("Full screen", "fullscreen").checkable(false));
    }
    let mut menus = vec![("File".to_string(), Menu::new(file))];
    if !edit.is_empty() {
        menus.push(("Edit".to_string(), Menu::new(edit)));
    }
    if !view.is_empty() {
        menus.push(("View".to_string(), Menu::new(view)));
    }
    for (title, items) in spec.menus {
        menus.push((title, Menu::new(items)));
    }
    menus.push(("Help".to_string(), Menu::new(help)));
    let mut bar = MenuBar::new(menus);
    bar.auto_mnemonics();
    bar
}

pub struct ToolbarView {
    app: &'static str,
    state: rot_core::viewstate::ViewState,
}

impl ToolbarView {
    pub fn load(app: &'static str) -> ToolbarView {
        ToolbarView {
            app,
            state: rot_core::viewstate::ViewState::load(app),
        }
    }

    pub fn shown(&self) -> bool {
        self.state.toolbar
    }

    pub fn zoom(&self) -> Option<u8> {
        self.state.zoom
    }

    pub fn set_zoom(&mut self, level: u8) {
        if self.state.zoom != Some(level) {
            self.state.zoom = Some(level);
            self.state.save(self.app);
        }
    }

    pub fn apply(&self, ui: &mut Ui, toolbar: impl Into<crate::WidgetId>) {
        ui.set_hidden(toolbar, !self.state.toolbar);
    }

    pub fn toggle(
        &mut self,
        ui: &mut Ui,
        toolbar: impl Into<crate::WidgetId>,
        bar: crate::widget::Id<MenuBar>,
    ) {
        self.state.toolbar = !self.state.toolbar;
        self.state.save(self.app);
        self.apply(ui, toolbar);
        let shown = self.state.toolbar;
        ui.update(bar, |b| b.set_checked("toolbar", shown));
    }
}
