use crate::cmd::Command;
use std::path::PathBuf;

use rot_core::config::{LayerTexts, Loaded as ConfigLoaded};
use rot_core::watch::{self, Guard};
use rot_ui::StatusReport;
use rot_ui::standard::Configured;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, Button, Canvas, ClipData, Column, ColumnWidth, ComboBox, Container, DialogId,
    DialogResult, Elide, Empty, Event, FILE_OK, Field, FileDialog, Finder, Id, JobFailed, Label,
    Layout, LookOverride, MESSAGE_CONFIRM, MenuBar, MenuItem, MenuSpec, Message, MessageDialog,
    SearchField, Separator, Slider, Space, SplitPane, StatusBar, TEXT_MIMES, Table, Tabs,
    TextInput, Tone, ToolStrip, Ui, Waker, WidgetId, detail_grid, detail_row, standard_menu_bar,
};
use rot_ui::{Face, FacePin, Family, TextStyle};

use crate::cache;
use crate::config::{Config, Mode};
use crate::grid::Grid;
use crate::install;
use crate::meta::{self, Info, Traits};
use crate::rows::{Row, Rows};

const REGULAR_WEIGHT: u16 = 400;
const SIZES: [f32; 9] = [8.0, 10.0, 12.0, 14.0, 18.0, 24.0, 36.0, 48.0, 72.0];
const CATEGORIES: [&str; 9] = [
    "All families",
    "User",
    "System",
    "Monospace",
    "Serif",
    "Sans serif",
    "Script and display",
    "Variable",
    "Disabled",
];
const ALL_LANGUAGES: &str = "All languages";
const INFO_KEYS: [&str; 12] = [
    "Full name",
    "PostScript name",
    "Version",
    "Designer",
    "Vendor",
    "License",
    "License URL",
    "Copyright",
    "Glyphs",
    "File",
    "Scripts",
    "Source",
];

struct Entry {
    family: Family,
    user: bool,
    preview: bool,
    traits: Option<Traits>,
}

struct Loaded {
    info: Info,
    cps: Vec<u32>,
}

struct Pin {
    family: String,
    style: String,
    weight: u16,
    italic: bool,
    size: f32,
    pin: Option<FacePin>,
}

enum Tag {
    Remove(Vec<PathBuf>),
    Replace(Vec<(PathBuf, PathBuf)>),
}

struct Scanned {
    generation: u32,
    items: Vec<(String, Traits)>,
    unsaved: Option<String>,
}

struct NameSearch {
    query: String,
    hits: Vec<u32>,
    at: usize,
}

struct FontsChanged;

struct Cached(Result<(), String>);

struct Owner(PathBuf, Option<String>);

pub struct Fonts {
    cfg: Config,
    component: Component,
    menu: Id<MenuBar>,
    entries: Vec<Entry>,
    finder: Finder,
    previews: Vec<PathBuf>,
    selected: Option<usize>,
    face: usize,
    loaded: Option<Loaded>,
    owner: Option<String>,
    pin: Option<FacePin>,
    names: Option<NameSearch>,
    overrides: Vec<([u8; 4], bool)>,
    pins: Vec<Pin>,
    languages: Vec<String>,
    generation: u32,
    size: f32,
    table: Id<Table<Rows>>,
    search: Id<SearchField>,
    category: Id<ComboBox>,
    language: Id<ComboBox>,
    tabs: Id<Tabs>,
    sample: Id<TextInput>,
    slider: Id<Slider>,
    style_box: Id<ComboBox>,
    mode_box: Id<ComboBox>,
    preview: Id<Container>,
    info: Vec<Id<Label>>,
    features: Id<Table<Rows>>,
    axes: Id<Container>,
    axis_sliders: Vec<(Id<Slider>, [u8; 4])>,
    variations: Vec<([u8; 4], f32)>,
    canvas: Id<Canvas<Grid>>,
    goto: Id<TextInput>,
    glyph_info: Id<Label>,
    buffer: Id<TextInput>,
    add_button: WidgetId,
    copy_button: WidgetId,
    copy_buffer_button: WidgetId,
    compare: Id<Container>,
    status: Id<StatusBar>,
    waker: Option<Waker>,
    watcher: Option<Guard>,
    file_dialog: Option<DialogId>,
    preferences: Option<Option<String>>,
}

fn pangram(language: &str) -> &'static str {
    match language.split(['-', '_']).next().unwrap_or("") {
        "de" => {
            "Zw\u{f6}lf Boxk\u{e4}mpfer jagen Viktor quer \u{fc}ber den gro\u{df}en Sylter Deich."
        }
        "fr" => "Portez ce vieux whisky au juge blond qui fume.",
        "es" => "El veloz murci\u{e9}lago hind\u{fa} com\u{ed}a feliz cardillo y kiwi.",
        "ru" => {
            "\u{421}\u{44a}\u{435}\u{448}\u{44c} \u{435}\u{449}\u{451} \u{44d}\u{442}\u{438}\u{445} \u{43c}\u{44f}\u{433}\u{43a}\u{438}\u{445} \u{444}\u{440}\u{430}\u{43d}\u{446}\u{443}\u{437}\u{441}\u{43a}\u{438}\u{445} \u{431}\u{443}\u{43b}\u{43e}\u{43a}, \u{434}\u{430} \u{432}\u{44b}\u{43f}\u{435}\u{439} \u{447}\u{430}\u{44e}."
        }
        "el" => {
            "\u{39e}\u{3b5}\u{3c3}\u{3ba}\u{3b5}\u{3c0}\u{3ac}\u{3b6}\u{3c9} \u{3c4}\u{3b7}\u{3bd} \u{3c8}\u{3c5}\u{3c7}\u{3bf}\u{3c6}\u{3b8}\u{3cc}\u{3c1}\u{3b1} \u{3b2}\u{3b4}\u{3b5}\u{3bb}\u{3c5}\u{3b3}\u{3bc}\u{3af}\u{3b1}."
        }
        _ => "The quick brown fox jumps over the lazy dog. 0123456789",
    }
}

fn menu_bar() -> MenuBar {
    let item = |label: &str, command: Command| MenuItem::new(label, command);
    standard_menu_bar(MenuSpec {
        file: vec![
            item("Install fonts\u{2026}", Command::Install),
            item("Remove font", Command::Remove),
            item("Show package in Software", Command::ShowInSoftware),
            item("Disable or enable family", Command::ToggleEnabled),
        ],
        edit: vec![item("Copy character", Command::CopyGlyph)],
        view: vec![
            item("Preview", Command::TabPreview),
            item("Details", Command::TabDetails),
            item("Characters", Command::TabCharacters),
            item("Comparison", Command::TabCompare),
            MenuItem::separator(),
            item("Add to comparison", Command::Compare),
            item("Clear comparison", Command::ClearCompare),
        ],
        menus: vec![(
            "Use".to_string(),
            vec![
                item("As the interface font", Command::UseUi),
                item("As the document font", Command::UseDocument),
                item("As the monospace font", Command::UseMono),
            ],
        )],
        ..MenuSpec::default()
    })
}

impl Fonts {
    pub fn build(
        ui: &mut Ui,
        loaded: ConfigLoaded<Config>,
        component: Component,
        files: Vec<PathBuf>,
        preferences: Option<Option<String>>,
    ) -> Fonts {
        let problem = problem_line(&loaded.problems);
        let cfg = loaded.value;
        let m = ui.theme().metrics;
        let root = ui.root();
        ui.accept_drops(root, &["text/uri-list"]);
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(root, menu_bar(), Layout::default());
        ui.add(root, Separator::horizontal(), Layout::default());
        let split = ui.add(
            root,
            SplitPane::side(&m).position(m.sidebar_w + m.search_w),
            Layout::default().grow(1.0),
        );
        let left = ui.add(
            split,
            Container::new(),
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .pad(Space::Sm),
        );
        let filters = ToolStrip::new(ui, left);
        let search = filters.search(ui, "Search families");
        let category = filters.add(
            ui,
            ComboBox::new(CATEGORIES, Some(0)),
            Layout::default().grow(1.0),
        );
        let language = filters.add(
            ui,
            ComboBox::new([ALL_LANGUAGES], Some(0)),
            Layout::default().grow(1.0),
        );
        let table = ui.add(
            left,
            Table::new(
                vec![
                    Column::new("Family").width(ColumnWidth::Fr(1.0)),
                    Column::new("Styles").chars(6.0).numeric(true),
                    Column::new("Source").chars(10.0),
                ],
                Rows::default(),
            ),
            Layout::default().grow(1.0),
        );
        let tabs = ui.add(
            split,
            Tabs::new(["Preview", "Details", "Characters", "Comparison"]),
            Layout::default().grow(1.0),
        );
        let page = || {
            Layout::column()
                .align(Align::Stretch)
                .gap(Space::Sm)
                .pad(Space::Sm)
        };
        let preview_page = ui.add(tabs, Container::new(), page());
        let controls = ui.add(
            preview_page,
            Container::new(),
            Layout::row().wrap().gap(Space::Sm),
        );
        let language_tag = rot_core::locale::language_tag().unwrap_or_default();
        let initial = if cfg.fonts.sample.is_empty() {
            pangram(&language_tag).to_owned()
        } else {
            cfg.fonts.sample.clone()
        };
        let sample = ui.add(
            controls,
            TextInput::new().with_value(initial),
            Layout::default().grow(1.0),
        );
        ui.update(sample, |t| t.select(0..0));
        let size = f64::from(cfg.fonts.size.clamp(8, 144));
        let slider = ui.add(
            controls,
            Slider::new(8.0, 144.0, size).unit("px"),
            Layout::default().width(m.form_control_w),
        );
        let style_box = ui.add(
            controls,
            ComboBox::new(Vec::<String>::new(), None),
            Layout::default(),
        );
        let mode = Mode::parse(&cfg.fonts.mode);
        let mode_box = ui.add(
            controls,
            ComboBox::new(
                Mode::ALL.iter().map(|m| m.label()),
                Mode::ALL.iter().position(|x| *x == mode),
            ),
            Layout::default(),
        );
        let preview = ui.add(
            preview_page,
            Container::new(),
            Layout::scroll().align(Align::Stretch).gap(Space::Sm),
        );
        let details_page = ui.add(tabs, Container::new(), page());
        let grid = detail_grid(ui, details_page);
        let mut info = Vec::new();
        for key in INFO_KEYS {
            let row = detail_row(ui, grid);
            ui.add(
                row.label,
                Label::new(key).tone(Tone::Muted),
                Layout::default(),
            );
            info.push(ui.add(row.value, Label::new("").wrap(true), Layout::default()));
        }
        let features = ui.add(
            details_page,
            Table::new(
                vec![
                    Column::new("Tag").width(ColumnWidth::Auto),
                    Column::new("OpenType feature").width(ColumnWidth::Fr(1.0)),
                    Column::new("Preview").chars(9.0),
                ],
                Rows::default(),
            )
            .visible_rows(6),
            Layout::default().grow(1.0),
        );
        let axes = ui.add(
            details_page,
            Container::new(),
            Layout::column().align(Align::Stretch).gap(Space::Xs),
        );
        let chars_page = ui.add(tabs, Container::new(), page());
        let canvas = ui.add(
            chars_page,
            Canvas::new(Grid::new(cfg.fonts.cell_px as f32)).focusable(true),
            Layout::default().grow(1.0),
        );
        let glyph_row = ui.add(chars_page, Container::new(), Layout::row().gap(Space::Sm));
        let goto = ui.add(
            glyph_row,
            TextInput::new().placeholder("Go to U+00E9 or a character"),
            Layout::default().width(m.form_control_w),
        );
        let glyph_info = ui.add(glyph_row, Label::new(""), Layout::default().grow(1.0));
        let add_button = ui
            .add(glyph_row, Button::new("Add"), Layout::default())
            .id();
        let copy_button = ui
            .add(glyph_row, Button::new("Copy"), Layout::default())
            .id();
        let buffer_row = ui.add(chars_page, Container::new(), Layout::row().gap(Space::Sm));
        let buffer = ui.add(
            buffer_row,
            TextInput::new().placeholder("Characters collected here"),
            Layout::default().grow(1.0),
        );
        let copy_buffer_button = ui
            .add(buffer_row, Button::new("Copy all"), Layout::default())
            .id();
        let compare = ui.add(
            tabs,
            Container::new(),
            Layout::scroll().gap(Space::Sm).pad(Space::Sm),
        );
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let mut app = Fonts {
            cfg,
            component,
            menu,
            entries: Vec::new(),
            finder: Finder::new(),
            previews: Vec::new(),
            selected: None,
            face: 0,
            loaded: None,
            owner: None,
            pin: None,
            names: None,
            overrides: Vec::new(),
            pins: Vec::new(),
            languages: Vec::new(),
            generation: 0,
            size: size as f32,
            table,
            search,
            category,
            language,
            tabs,
            sample,
            slider,
            style_box,
            mode_box,
            preview,
            info,
            features,
            axes,
            axis_sliders: Vec::new(),
            variations: Vec::new(),
            canvas,
            goto,
            glyph_info,
            buffer,
            add_button,
            copy_button,
            copy_buffer_button,
            compare,
            status,
            waker: None,
            watcher: None,
            file_dialog: None,
            preferences,
        };
        app.bind_keys(ui);
        app.preview_files(ui, files);
        if let Some(p) = problem {
            app.problem(ui, p);
        }
        ui.set_focus(Some(search.id()));
        app
    }

    fn preview_files(&mut self, ui: &mut Ui, files: Vec<PathBuf>) {
        let mut first = None;
        for f in files {
            match self.preview_file(ui, &f) {
                Ok(name) => first = first.or(Some(name)),
                Err(e) => self.problem(ui, e),
            }
        }
        self.reload(ui);
        if let Some(name) = first
            && let Some(i) = self.entries.iter().position(|e| e.family.name == name)
        {
            self.select(ui, Some(i));
            self.say(
                ui,
                format!("Previewing {name}. Choose File > Install Fonts to add it."),
            );
        }
    }

    fn show_in_software(&mut self, ui: &mut Ui) {
        if self.owner.is_none() {
            return self.problem(ui, "This font is not installed by a package.");
        }
        let argv = [
            "rot-software".to_owned(),
            "--search".to_owned(),
            self.owner.clone().unwrap_or_default(),
        ];
        if let Err(e) = rot_desktop::launch::launch(&argv, None) {
            self.problem(ui, format!("cannot open Software: {e:#}"));
        }
    }

    fn preview_file(&mut self, ui: &mut Ui, path: &std::path::Path) -> Result<String, String> {
        install::validate(path).map_err(|e| format!("{e:#}"))?;
        let names = ui
            .env()
            .text
            .borrow_mut()
            .add_font_file(path)
            .map_err(|e| format!("{e:#}"))?;
        if let Ok(p) = path.canonicalize() {
            self.previews.push(p);
        }
        names
            .into_iter()
            .next()
            .ok_or_else(|| format!("{} has no usable family", path.display()))
    }

    fn reload(&mut self, ui: &mut Ui) {
        let fams = ui.env().text.borrow_mut().families();
        self.entries = fams
            .into_iter()
            .map(|mut f| {
                f.faces.sort_by(|a, b| {
                    (a.italic, a.weight, &a.style).cmp(&(b.italic, b.weight, &b.style))
                });
                disambiguate(&mut f.faces);
                let user = f.faces.iter().any(|x| install::is_user(&x.path));
                let preview = !user && f.faces.iter().any(|x| self.previews.contains(&x.path));
                Entry {
                    family: f,
                    user,
                    preview,
                    traits: None,
                }
            })
            .collect();
        self.finder = Finder::new();
        for e in &self.entries {
            self.finder.add([(Field::Title, e.family.name.as_str())]);
        }
        self.generation = self.generation.wrapping_add(1);
        self.start_scan();
        self.selected = None;
        self.fill_table(ui);
        self.select(ui, None);
    }

    fn watch_fonts(&self, waker: &Waker) -> Option<Guard> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let roots = [
            install::user_dir().ok(),
            Some(PathBuf::from("/usr/share/fonts")),
        ];
        for root in roots.into_iter().flatten() {
            if let Ok(read) = std::fs::read_dir(&root) {
                dirs.extend(
                    read.filter_map(Result::ok)
                        .map(|e| e.path())
                        .filter(|p| p.is_dir()),
                );
            }
            dirs.push(root);
        }
        let sink = waker.clone();
        watch::watch_batched("rot-fonts-watch", &dirs, move |_| sink.send(FontsChanged)).ok()
    }

    fn refresh_families(&mut self, ui: &mut Ui) {
        let keep = self.face().map(|(e, _)| e.family.name.clone());
        ui.env().text.borrow_mut().reload_fonts();
        self.reload(ui);
        if let Some(name) = keep
            && let Some(i) = self.entries.iter().position(|e| e.family.name == name)
        {
            self.select(ui, Some(i));
        }
    }

    fn start_scan(&mut self) {
        let Some(w) = &self.waker else { return };
        let generation = self.generation;
        let work: Vec<(String, PathBuf, u32)> = self
            .entries
            .iter()
            .filter_map(|e| {
                e.family
                    .faces
                    .first()
                    .map(|f| (e.family.name.clone(), f.path.clone(), f.index))
            })
            .collect();
        let _ = w.spawn_job("fonts-scan", move || {
            let (items, unsaved) = cache::scan(work);
            Scanned {
                generation,
                items,
                unsaved,
            }
        });
    }

    fn scanned(&mut self, ui: &mut Ui, s: Scanned) {
        if s.generation != self.generation {
            return;
        }
        if let Some(e) = &s.unsaved {
            self.problem(ui, format!("The font details cache was not saved: {e}"));
        }
        for (name, t) in s.items {
            if let Some(e) = self.entries.iter_mut().find(|e| e.family.name == name) {
                e.traits = Some(t);
            }
        }
        let mut langs: Vec<String> = self
            .entries
            .iter()
            .filter_map(|e| e.traits.as_ref())
            .flat_map(|t| t.scripts.iter().cloned())
            .collect();
        langs.sort_unstable();
        langs.dedup();
        self.languages = langs;
        let items: Vec<String> = std::iter::once(ALL_LANGUAGES.to_owned())
            .chain(self.languages.iter().cloned())
            .collect();
        ui.update(self.language, |c| {
            let a = c.set_items(items);
            let b = c.set_value(Some(0));
            a | b
        });
        self.fill_table(ui);
    }

    fn matches(&self, e: &Entry, category: usize, language: usize) -> bool {
        let traits = e.traits.as_ref();
        let by_category = match category {
            1 => e.user || e.preview,
            2 => !e.user && !e.preview,
            3 => traits.is_some_and(|t| t.mono),
            4 => traits.is_some_and(|t| matches!(t.class, 1..=5 | 7)),
            5 => traits.is_some_and(|t| t.class == 8),
            6 => traits.is_some_and(|t| matches!(t.class, 9 | 10)),
            7 => traits.is_some_and(|t| t.variable),
            8 => self.is_disabled(&e.family.name),
            _ => true,
        };
        let by_language = match language.checked_sub(1).and_then(|i| self.languages.get(i)) {
            Some(l) => traits.is_some_and(|t| t.scripts.contains(l)),
            None => true,
        };
        by_category && by_language
    }

    fn is_disabled(&self, family: &str) -> bool {
        self.cfg.fonts.disabled.iter().any(|d| d == family)
    }

    fn reject_paths(&self, disabled: &[String]) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self
            .entries
            .iter()
            .filter(|e| disabled.contains(&e.family.name))
            .flat_map(|e| e.family.faces.iter().map(|f| f.path.clone()))
            .collect();
        paths.sort();
        paths.dedup();
        paths
    }

    fn toggle_enabled(&mut self, ui: &mut Ui) {
        let Some((e, _)) = self.face() else {
            self.problem(ui, "Choose a font family first.");
            return;
        };
        if e.preview {
            self.problem(ui, "Install the font before disabling it.");
            return;
        }
        let name = e.family.name.clone();
        let mut disabled = self.cfg.fonts.disabled.clone();
        let now_off = match disabled.iter().position(|d| *d == name) {
            Some(i) => {
                disabled.remove(i);
                false
            }
            None => {
                disabled.push(name.clone());
                true
            }
        };
        let paths = self.reject_paths(&disabled);
        let list = toml::Value::Array(
            disabled
                .iter()
                .map(|d| toml::Value::String(d.clone()))
                .collect(),
        );
        let saved = self
            .component
            .set_value("fonts.disabled", list)
            .and_then(|()| install::write_rejects(&paths));
        if let Err(e) = saved {
            self.problem(ui, format!("{e:#}"));
            return;
        }
        self.cfg.fonts.disabled = disabled;
        self.fill_table(ui);
        self.say(
            ui,
            format!(
                "{name} is now {}. Updating the font cache\u{2026}",
                if now_off { "disabled" } else { "enabled" }
            ),
        );
        self.cache(ui);
    }

    fn fill_table(&mut self, ui: &mut Ui) {
        let query = ui
            .get(self.search)
            .map(|s| s.value().to_owned())
            .unwrap_or_default();
        let category = ui.get(self.category).and_then(ComboBox::value).unwrap_or(0);
        let language = ui.get(self.language).and_then(ComboBox::value).unwrap_or(0);
        let rows: Vec<Row> = self
            .finder
            .run(&query)
            .into_iter()
            .filter_map(|f| Some((f.item, self.entries.get(f.item)?, f.marks)))
            .filter(|(_, e, _)| self.matches(e, category, language))
            .map(|(i, e, marks)| Row {
                key: i as u64,
                marks,
                cells: vec![
                    e.family.name.clone(),
                    e.family.faces.len().to_string(),
                    if self.is_disabled(&e.family.name) {
                        "Disabled".to_owned()
                    } else if e.preview {
                        "Preview".to_owned()
                    } else if e.user {
                        "User".to_owned()
                    } else {
                        "System".to_owned()
                    },
                ],
            })
            .collect();
        let shown = rows.len();
        let total = self.entries.len();
        let note = if total == 0 {
            Empty::new("No font families are installed.")
        } else {
            Empty::new("No families match.").hint("Clear the search or the filters.")
        };
        ui.update(self.table, |t| {
            let change = t.update(|m| m.set(rows));
            t.set_empty(Some(note));
            change
        });
        ui.update(self.status, |s| {
            s.set_field("count", format!("{shown} of {total} families"))
        });
        if let Some(i) = self.selected {
            ui.update(self.table, |t| t.select_keys(&[i as u64]));
        }
    }

    fn face(&self) -> Option<(&Entry, &Face)> {
        let e = self.entries.get(self.selected?)?;
        Some((e, e.family.faces.get(self.face)?))
    }

    fn select(&mut self, ui: &mut Ui, index: Option<usize>) {
        self.selected = index.filter(|i| *i < self.entries.len());
        self.face = self
            .selected
            .and_then(|i| self.entries.get(i))
            .and_then(|e| {
                e.family
                    .faces
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, f)| (f.italic, f.weight.abs_diff(REGULAR_WEIGHT)))
                    .map(|(i, _)| i)
            })
            .unwrap_or(0);
        self.overrides.clear();
        self.variations.clear();
        let styles: Vec<String> = self
            .selected
            .and_then(|i| self.entries.get(i))
            .map(|e| e.family.faces.iter().map(|f| f.style.clone()).collect())
            .unwrap_or_default();
        let at = self.face;
        ui.update(self.style_box, |c| {
            let a = c.set_items(styles);
            let b = c.set_value(Some(at));
            a | b
        });
        if let Some(i) = self.selected {
            ui.update(self.table, |t| t.select_keys(&[i as u64]));
        }
        self.load_face(ui);
    }

    fn load_face(&mut self, ui: &mut Ui) {
        self.loaded = self.face().and_then(|(_, f)| {
            let bytes = meta::read_file(&f.path)?;
            Some(Loaded {
                info: meta::info(&bytes, f.index)?,
                cps: meta::codepoints(&bytes, f.index),
            })
        });
        let face = self.face().map(|(_, f)| f.clone());
        self.pin = face.and_then(|f| ui.env().text.borrow_mut().pin_face(&f).ok());
        rot_sys::mem::release_heap();
        self.owner = None;
        self.names = None;
        let path = self
            .face()
            .filter(|(e, _)| !e.user && !e.preview)
            .map(|(_, f)| f.path.clone());
        if let (Some(p), Some(w)) = (path, &self.waker) {
            let _ = w.spawn_job("fonts-owner", move || {
                let o = install::owner(&p);
                Owner(p, o)
            });
        }
        self.refresh_details(ui);
        self.refresh_grid(ui);
        ui.scroll_to_top(self.preview.id());
        self.refresh_preview(ui);
    }

    fn source_text(&self) -> String {
        match self.face() {
            None => String::new(),
            Some((e, _)) if e.preview => "Preview only, not installed".to_owned(),
            Some((e, _)) if e.user => "Installed for you".to_owned(),
            Some(_) => match &self.owner {
                Some(p) => format!("Installed by package {p}"),
                None => "Installed on the system".to_owned(),
            },
        }
    }

    fn refresh_details(&mut self, ui: &mut Ui) {
        let source = self.source_text();
        let file = self
            .face()
            .map(|(_, f)| {
                let ext = f
                    .path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_uppercase();
                format!("{} ({ext})", f.path.display())
            })
            .unwrap_or_default();
        let texts: Vec<String> = match &self.loaded {
            Some(l) => {
                let i = &l.info;
                vec![
                    i.full_name.clone(),
                    i.postscript.clone(),
                    i.version.clone(),
                    i.designer.clone(),
                    i.vendor.clone(),
                    i.license.clone(),
                    i.license_url.clone(),
                    i.copyright.clone(),
                    i.glyphs.to_string(),
                    file,
                    i.scripts.join(", "),
                    source,
                ]
            }
            None => vec![String::new(); INFO_KEYS.len()],
        };
        for (id, t) in self.info.clone().into_iter().zip(texts) {
            ui.update(id, |l| l.set_text(t));
        }
        let feature_rows: Vec<Row> = self
            .loaded
            .as_ref()
            .map(|l| {
                l.info
                    .features
                    .iter()
                    .enumerate()
                    .map(|(n, f)| Row {
                        key: n as u64,
                        marks: Vec::new(),
                        cells: vec![
                            tag_text(f.tag),
                            f.name.clone(),
                            match self.overrides.iter().find(|(t, _)| *t == f.tag) {
                                Some((_, true)) => "on".to_owned(),
                                Some((_, false)) => "off".to_owned(),
                                None => "default".to_owned(),
                            },
                        ],
                    })
                    .collect()
            })
            .unwrap_or_default();
        ui.update(self.features, |t| t.update(|m| m.set(feature_rows)));
        self.rebuild_axes(ui);
    }

    fn rebuild_axes(&mut self, ui: &mut Ui) {
        let parent = self.axes.id();
        self.clear(ui, parent);
        self.axis_sliders.clear();
        let axes = self
            .loaded
            .as_ref()
            .map(|l| l.info.axes.clone())
            .unwrap_or_default();
        let label_w = ui.theme().metrics.form_label_w;
        for a in axes {
            let tag = tag_bytes(&a.tag);
            let value = self
                .variations
                .iter()
                .find(|(t, _)| *t == tag)
                .map_or(a.default, |(_, v)| *v);
            let row = ui.add(parent, Container::new(), Layout::row().gap(Space::Sm));
            let title = if a.name.is_empty() {
                a.tag.clone()
            } else {
                format!("{} ({})", a.name, a.tag)
            };
            ui.add(row, Label::new(title), Layout::default().width(label_w));
            let slider = ui.add(
                row,
                Slider::new(f64::from(a.min), f64::from(a.max), f64::from(value))
                    .decimals(1)
                    .show_value(true),
                Layout::default().grow(1.0),
            );
            self.axis_sliders.push((slider, tag));
        }
    }

    fn axis_changed(&mut self, ui: &mut Ui, w: WidgetId) -> bool {
        let Some((slider, tag)) = self.axis_sliders.iter().find(|(s, _)| s.id() == w).copied()
        else {
            return false;
        };
        let Some(v) = ui.get(slider).map(|s| s.value() as f32) else {
            return true;
        };
        match self.variations.iter_mut().find(|(t, _)| *t == tag) {
            Some(e) => e.1 = v,
            None => self.variations.push((tag, v)),
        }
        self.refresh_preview(ui);
        true
    }

    fn refresh_grid(&mut self, ui: &mut Ui) {
        let cell = self.cfg.fonts.cell_px as f32;
        let shown = self
            .face()
            .map(|(e, f)| (e.family.name.clone(), f.weight, f.italic));
        let alias = self.pin.as_ref().map(|p| p.alias().to_owned());
        let cps = self
            .loaded
            .as_ref()
            .map(|l| l.cps.clone())
            .unwrap_or_default();
        ui.update(self.canvas, |c| {
            c.update(|g| {
                g.set_cell(cell);
                match shown {
                    Some((name, w, i)) => g.show(alias.as_deref().unwrap_or(&name), w, i, cps),
                    None => g.show("", 400, false, Vec::new()),
                }
            });
            true
        });
        self.refresh_glyph(ui);
    }

    fn refresh_glyph(&mut self, ui: &mut Ui) {
        let text = match ui.get(self.canvas).and_then(|c| c.delegate().selected()) {
            Some(c) => {
                let mut utf8 = [0u8; 4];
                let bytes: Vec<String> = c
                    .encode_utf8(&mut utf8)
                    .bytes()
                    .map(|b| format!("{b:02X}"))
                    .collect();
                format!(
                    "{c}  U+{:04X}  UTF-8 {}  &#{};",
                    u32::from(c),
                    bytes.join(" "),
                    u32::from(c)
                )
            }
            None => ui
                .get(self.canvas)
                .map(|c| format!("{} characters", c.delegate().len()))
                .unwrap_or_default(),
        };
        ui.update(self.glyph_info, |l| l.set_text(text));
    }

    fn preview_style(&self, ui: &Ui, size: f32) -> Option<TextStyle> {
        let (e, f) = self.face()?;
        let ty = ui.theme().tokens.typography.clone();
        Some(
            TextStyle::ui(&ty)
                .family(self.pin.as_ref().map_or(&e.family.name, |p| p.alias()))
                .weight(f.weight)
                .italic(f.italic)
                .with_size(size)
                .features(&self.overrides)
                .variations(&self.variations),
        )
    }

    fn clear(&self, ui: &mut Ui, parent: WidgetId) {
        for c in ui.children(parent).to_vec() {
            ui.remove(c);
        }
    }

    fn refresh_preview(&mut self, ui: &mut Ui) {
        let parent = self.preview.id();
        self.clear(ui, parent);
        let text = ui
            .get(self.sample)
            .map(|s| s.value().to_owned())
            .unwrap_or_default();
        let mode = ui
            .get(self.mode_box)
            .and_then(ComboBox::value)
            .and_then(|i| Mode::ALL.get(i).copied())
            .unwrap_or(Mode::Waterfall);
        if self.selected.is_none() {
            ui.add(
                parent,
                Label::new("Choose a font family.").tone(Tone::Muted),
                Layout::default(),
            );
            return;
        }
        let rows: Vec<(f32, String)> = match mode {
            Mode::Waterfall => SIZES.iter().map(|s| (*s, text.clone())).collect(),
            Mode::Paragraph => vec![(self.size, [text.as_str(); 4].join(" "))],
            Mode::Single => vec![(self.size, text)],
        };
        for (size, t) in rows {
            let Some(style) = self.preview_style(ui, size) else {
                continue;
            };
            let label = ui.add(
                parent,
                Label::new(t)
                    .wrap(mode != Mode::Waterfall)
                    .elide(Elide::End),
                Layout::default(),
            );
            ui.set_look(label.id(), LookOverride::font(style));
        }
    }

    fn refresh_compare(&mut self, ui: &mut Ui) {
        let parent = self.compare.id();
        self.clear(ui, parent);
        let text = ui
            .get(self.sample)
            .map(|s| s.value().to_owned())
            .unwrap_or_default();
        if self.pins.is_empty() {
            ui.add(
                parent,
                Label::new("Press F8 to pin the font you are viewing.").tone(Tone::Muted),
                Layout::default(),
            );
            return;
        }
        let ty = ui.theme().tokens.typography.clone();
        for p in &self.pins {
            ui.add(
                parent,
                Label::new(format!("{} {}, {} px", p.family, p.style, p.size)).tone(Tone::Muted),
                Layout::default(),
            );
            let style = TextStyle::ui(&ty)
                .family(p.pin.as_ref().map_or(&p.family, |q| q.alias()))
                .weight(p.weight)
                .italic(p.italic)
                .with_size(p.size);
            let label = ui.add(
                parent,
                Label::new(text.clone()).wrap(true),
                Layout::default(),
            );
            ui.set_look(label.id(), LookOverride::font(style));
        }
    }

    fn pin(&mut self, ui: &mut Ui) {
        let Some((e, f)) = self.face() else {
            self.problem(ui, "Choose a font first.");
            return;
        };
        let face = f.clone();
        let handle = ui.env().text.borrow_mut().pin_face(&face).ok();
        let pin = Pin {
            pin: handle,
            family: e.family.name.clone(),
            style: f.style.clone(),
            weight: f.weight,
            italic: f.italic,
            size: self.size,
        };
        self.pins.push(pin);
        self.refresh_compare(ui);
        self.say(ui, "Added to the comparison.");
    }

    fn set_tab(&mut self, ui: &mut Ui, i: usize) {
        ui.update(self.tabs, |t| t.set_value(i));
    }

    fn install_command(&mut self, ui: &mut Ui) {
        if let Some((e, _)) = self.face()
            && e.preview
        {
            let sources: Vec<PathBuf> = {
                let mut v: Vec<PathBuf> = e.family.faces.iter().map(|f| f.path.clone()).collect();
                v.sort();
                v.dedup();
                v
            };
            self.install_files(ui, sources);
            return;
        }
        let dlg = FileDialog::open()
            .multiple(true)
            .title("Install fonts")
            .filter("Fonts", &["*.ttf", "*.otf", "*.ttc", "*.otc"])
            .filter("All files", &[]);
        self.file_dialog = Some(ui.open_file_dialog(dlg));
    }

    fn install_files(&mut self, ui: &mut Ui, sources: Vec<PathBuf>) {
        let mut fresh = Vec::new();
        let mut existing = Vec::new();
        for s in sources {
            match install::destination(&s) {
                Ok(d) if d.exists() => existing.push((s, d)),
                Ok(d) => fresh.push((s, d)),
                Err(e) => {
                    self.problem(ui, format!("{e:#}"));
                    return;
                }
            }
        }
        if !existing.is_empty() {
            let mut m = MessageDialog::confirm(
                "Replace fonts",
                "These fonts are already installed.",
                "Replace",
            )
            .destructive();
            for (_, d) in &existing {
                m = m.change(d.display().to_string());
            }
            ui.open_dialog_tagged(m.spec(), Tag::Replace(existing));
        }
        self.copy_all(ui, fresh);
    }

    fn copy_all(&mut self, ui: &mut Ui, pairs: Vec<(PathBuf, PathBuf)>) {
        if pairs.is_empty() {
            return;
        }
        let mut done = 0;
        for (s, d) in &pairs {
            match install::copy(s, d) {
                Ok(()) => done += 1,
                Err(e) => self.problem(ui, format!("{e:#}")),
            }
        }
        if done > 0 {
            self.say(
                ui,
                format!("Installed {done} font files. Updating the font cache\u{2026}"),
            );
            self.cache(ui);
        }
    }

    fn cache(&mut self, ui: &mut Ui) {
        let Some(w) = &self.waker else { return };
        match w.spawn_job("fonts-cache", || Cached(install::refresh_cache())) {
            Ok(()) => {}
            Err(e) => self.problem(ui, format!("cannot start fc-cache: {e}")),
        }
    }

    fn cached(&mut self, ui: &mut Ui, c: Cached) {
        match c.0 {
            Ok(()) => {
                ui.env().text.borrow_mut().reload_fonts();
                ui.damage_all();
                self.reload(ui);
                self.say(ui, "The font cache is up to date.");
            }
            Err(e) => self.problem(ui, format!("fc-cache: {e}")),
        }
    }

    fn remove_command(&mut self, ui: &mut Ui) {
        let Some((e, _)) = self.face() else {
            return;
        };
        if !e.user {
            self.problem(ui, "Only fonts installed for you can be removed.");
            return;
        }
        let name = e.family.name.clone();
        let mut paths: Vec<PathBuf> = e
            .family
            .faces
            .iter()
            .map(|f| f.path.clone())
            .filter(|p| install::is_user(p))
            .collect();
        paths.sort();
        paths.dedup();
        let mut m = MessageDialog::confirm(
            "Remove font",
            format!("Move {name} to the Trash?"),
            "Move to Trash",
        );
        for p in &paths {
            m = m.change(p.display().to_string());
        }
        ui.open_dialog_tagged(m.spec(), Tag::Remove(paths));
    }

    fn remove_files(&mut self, ui: &mut Ui, paths: Vec<PathBuf>) {
        let mut done = 0;
        for p in &paths {
            match install::remove(p) {
                Ok(()) => done += 1,
                Err(e) => self.problem(ui, format!("{e:#}")),
            }
        }
        if done > 0 {
            self.say(ui, "Moved to the Trash. Updating the font cache\u{2026}");
            self.cache(ui);
        }
    }

    fn use_font(&mut self, ui: &mut Ui, key: &str) {
        let Some((e, _)) = self.face() else {
            self.problem(ui, "Choose a font first.");
            return;
        };
        let name = e.family.name.clone();
        let validator =
            rot_core::config::rot_toml_validator(Some(&rot_core::appearance::appearance_check));
        let result = rot_core::config::user_path().and_then(|f| {
            rot_core::config::set_key(
                &f,
                &format!("appearance.{key}"),
                toml::Value::String(name.clone()),
                rot_core::config::SCHEMA,
                &validator,
            )
        });
        match result {
            Ok(()) => self.say(ui, format!("{name} is now the {} font.", font_role(key))),
            Err(e) => self.problem(ui, format!("{e:#}")),
        }
    }

    fn copy_text(&mut self, ui: &mut Ui, text: String) {
        if text.is_empty() {
            return;
        }
        ui.set_clipboard(ClipData::text(text.clone()));
        self.say(ui, format!("Copied {text}"));
    }

    fn copy_glyph(&mut self, ui: &mut Ui) {
        if let Some(c) = ui.get(self.canvas).and_then(|c| c.delegate().selected()) {
            self.copy_text(ui, c.to_string());
        }
    }

    fn add_glyph(&mut self, ui: &mut Ui) {
        if let Some(c) = ui.get(self.canvas).and_then(|c| c.delegate().selected()) {
            ui.update(self.buffer, |b| {
                let v = format!("{}{c}", b.value());
                b.set_value(v)
            });
        }
    }

    fn by_name(&mut self, text: &str) -> Option<(u32, String)> {
        let query = text.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return None;
        }
        let again = self.names.as_ref().is_some_and(|n| n.query == query);
        if !again {
            let hits: Vec<u32> = self
                .loaded
                .as_ref()
                .map(|l| {
                    l.cps
                        .iter()
                        .copied()
                        .filter(|cp| {
                            char::from_u32(*cp)
                                .and_then(unicode_names2::name)
                                .map(|n| n.to_string().to_lowercase())
                                .is_some_and(|n| words.iter().all(|w| n.contains(w)))
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.names = Some(NameSearch {
                query,
                hits,
                at: usize::MAX,
            });
        }
        let found = self.names.as_mut().and_then(|n| {
            n.at = n.at.wrapping_add(1);
            if n.at >= n.hits.len() {
                n.at = 0;
            }
            n.hits.get(n.at).map(|cp| (*cp, n.at, n.hits.len()))
        });
        found.map(|(cp, at, total)| {
            (
                cp,
                format!("Match {} of {total}. Press Enter for the next.", at + 1),
            )
        })
    }

    fn goto(&mut self, ui: &mut Ui) {
        let text = ui
            .get(self.goto)
            .map(|g| g.value().trim().to_owned())
            .unwrap_or_default();
        let hex = text
            .strip_prefix("U+")
            .or_else(|| text.strip_prefix("u+"))
            .or_else(|| text.strip_prefix("0x"));
        let mut note = None;
        let cp = match hex {
            Some(h) => u32::from_str_radix(h, 16).ok(),
            None => {
                let mut it = text.chars();
                match (it.next(), it.next()) {
                    (Some(c), None) => Some(u32::from(c)),
                    _ => match self.by_name(&text) {
                        Some((cp, n)) => {
                            note = Some(n);
                            Some(cp)
                        }
                        None => u32::from_str_radix(&text, 16).ok(),
                    },
                }
            }
        };
        let Some(cp) = cp else {
            self.problem(
                ui,
                format!("{text:?} is not a code point, a character or part of a Unicode name."),
            );
            return;
        };
        ui.update(self.canvas, |c| c.update(|g| g.select_at_or_after(cp)));
        self.refresh_glyph(ui);
        if let Some(note) = note {
            self.say(ui, note);
        }
    }

    fn toggle_feature(&mut self, ui: &mut Ui, key: u64) {
        let Some(tag) = self
            .loaded
            .as_ref()
            .and_then(|l| {
                usize::try_from(key)
                    .ok()
                    .and_then(|k| l.info.features.get(k))
            })
            .map(|f| f.tag)
        else {
            return;
        };
        match self.overrides.iter().position(|(t, _)| *t == tag) {
            None => self.overrides.push((tag, true)),
            Some(i) => {
                if self.overrides.get(i).is_some_and(|(_, on)| *on) {
                    if let Some(o) = self.overrides.get_mut(i) {
                        o.1 = false;
                    }
                } else {
                    self.overrides.remove(i);
                }
            }
        }
        self.refresh_details(ui);
        self.refresh_preview(ui);
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        if self.handle_standard(ui, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        match cmd {
            Command::Quit | Command::Close => ui.quit(),
            Command::Refresh => self.refresh_families(ui),
            Command::Install => self.install_command(ui),
            Command::Remove => self.remove_command(ui),
            Command::ShowInSoftware => self.show_in_software(ui),
            Command::ToggleEnabled => self.toggle_enabled(ui),
            Command::Compare => self.pin(ui),
            Command::ClearCompare => {
                self.pins.clear();
                self.refresh_compare(ui);
            }
            Command::TabPreview => self.set_tab(ui, 0),
            Command::TabDetails => self.set_tab(ui, 1),
            Command::TabCharacters => self.set_tab(ui, 2),
            Command::TabCompare => {
                self.refresh_compare(ui);
                self.set_tab(ui, 3);
            }
            Command::UseUi => self.use_font(ui, "font"),
            Command::UseDocument => self.use_font(ui, "document_font"),
            Command::UseMono => self.use_font(ui, "mono_font"),
            Command::CopyGlyph | Command::Copy => self.copy_glyph(ui),
            Command::Paste => ui.paste_as(self.goto.id(), &TEXT_MIMES),
            Command::Find => ui.set_focus(Some(self.search.id())),
        }
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, result: DialogResult) {
        if self.file_dialog == Some(id) {
            self.file_dialog = None;
            if result.is(FILE_OK) {
                let paths = result.paths();
                self.install_files(ui, paths);
            }
            return;
        }
        match ui.take_dialog_tag::<Tag>(id) {
            Some(Tag::Remove(paths)) if result.is(MESSAGE_CONFIRM) => self.remove_files(ui, paths),
            Some(Tag::Replace(pairs)) if result.is(MESSAGE_CONFIRM) => self.copy_all(ui, pairs),
            _ => {}
        }
    }
}

fn tag_bytes(tag: &str) -> [u8; 4] {
    let mut out = [b' '; 4];
    for (slot, b) in out.iter_mut().zip(tag.bytes()) {
        *slot = b;
    }
    out
}

fn tag_text(tag: [u8; 4]) -> String {
    tag.iter().map(|b| char::from(*b)).collect()
}

fn font_role(key: &str) -> &'static str {
    match key {
        "document_font" => "document",
        "mono_font" => "monospace",
        _ => "interface",
    }
}

impl App for Fonts {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        self.watcher = self.watch_fonts(&waker);
        self.waker = Some(waker);
        self.start_scan();
        if let Some(focus) = self.preferences.take() {
            self.preferences(ui, focus.as_deref());
        }
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<FontsChanged>() {
            Ok(_) => return self.refresh_families(ui),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Scanned>() {
            Ok(s) => return self.scanned(ui, *s),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Cached>() {
            Ok(c) => return self.cached(ui, *c),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Owner>() {
            Ok(o) => {
                let current = self.face().map(|(_, f)| f.path.clone());
                if current.as_ref() == Some(&o.0) {
                    self.owner = o.1;
                    self.refresh_details(ui);
                }
                return;
            }
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        self.reconfigure(ui, texts);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::CloseRequested => self.run(ui, Command::Quit),
            Event::Command(c) => self.command(ui, &c),
            Event::RowSelected(w, Some(key)) if w == self.table.id() => {
                self.select(ui, usize::try_from(key).ok());
            }
            Event::RowActivated(w, key) if w == self.features.id() => self.toggle_feature(ui, key),
            Event::Changed(w) if w == self.search.id() => self.fill_table(ui),
            Event::SelectionChanged(w, _) if w == self.category.id() || w == self.language.id() => {
                self.fill_table(ui);
            }
            Event::Changed(w) if w == self.sample.id() => {
                self.refresh_preview(ui);
                self.refresh_compare(ui);
            }
            Event::Changed(w) if self.axis_changed(ui, w) => {}
            Event::Changed(w) if w == self.slider.id() => {
                if let Some(v) = ui.get(self.slider).map(Slider::value) {
                    self.size = v as f32;
                    self.refresh_preview(ui);
                }
            }
            Event::SelectionChanged(w, i) if w == self.style_box.id() => {
                self.face = i;
                self.overrides.clear();
                self.variations.clear();
                self.load_face(ui);
            }
            Event::SelectionChanged(w, _) if w == self.mode_box.id() => self.refresh_preview(ui),
            Event::SelectionChanged(w, _) if w == self.canvas.id() => self.refresh_glyph(ui),
            Event::Activated(w, _) if w == self.canvas.id() => self.add_glyph(ui),
            Event::Submitted(w) if w == self.goto.id() => self.goto(ui),
            Event::Clicked(w) if w == self.add_button => self.add_glyph(ui),
            Event::Clicked(w) if w == self.copy_button => self.copy_glyph(ui),
            Event::Clicked(w) if w == self.copy_buffer_button => {
                let t = ui
                    .get(self.buffer)
                    .map(|b| b.value().to_owned())
                    .unwrap_or_default();
                self.copy_text(ui, t);
            }
            Event::Dropped(_, data, _) => {
                let paths = data
                    .produce("text/uri-list")
                    .map(|b| rot_ui::uri_list_paths(&b))
                    .unwrap_or_default();
                self.preview_files(ui, paths);
            }
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            _ => {}
        }
    }
}

fn disambiguate(faces: &mut [Face]) {
    let styles: Vec<String> = faces.iter().map(|f| f.style.clone()).collect();
    for f in faces.iter_mut() {
        if styles.iter().filter(|s| **s == f.style).count() > 1
            && let Some(name) = f.path.file_name().and_then(|n| n.to_str())
        {
            f.style = format!("{} ({name}#{})", f.style, f.index);
        }
    }
}

impl StatusReport for Fonts {
    fn status_bar(&self) -> Id<StatusBar> {
        self.status
    }
}

impl rot_ui::standard::Configured for Fonts {
    fn commands(&self) -> Option<rot_ui::standard::Commands> {
        Some(rot_ui::standard::Commands::of::<Command>())
    }

    fn standard(&self) -> rot_ui::standard::Standard<'_> {
        rot_ui::standard::Standard {
            component: &self.component,
            keys: &self.cfg.keys,
            menu: self.menu,
            about: rot_ui::about!("Fonts", "org.rot.Fonts"),
        }
    }

    fn apply_config(&mut self, ui: &mut Ui, texts: &rot_core::config::LayerTexts) {
        let loaded = self.component.reload::<Config>(texts);
        let problem = problem_line(&loaded.problems);
        let old = std::mem::replace(&mut self.cfg, loaded.value);
        self.bind_keys(ui);
        if old.fonts.disabled != self.cfg.fonts.disabled && !self.entries.is_empty() {
            let paths = self.reject_paths(&self.cfg.fonts.disabled);
            match install::write_rejects(&paths) {
                Ok(()) => self.cache(ui),
                Err(e) => self.problem(ui, format!("{e:#}")),
            }
        }
        self.fill_table(ui);
        self.refresh_grid(ui);
        if let Some(p) = problem {
            self.problem(ui, p);
        }
    }
}
