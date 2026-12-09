use std::path::{Path, PathBuf};
use std::time::Duration;

use rot_core::config::{self, Migrations};
use rot_core::schema::{Key, PathKind, Schema, Ty};
use toml::{Table as TomlTable, Value as Toml};

use crate::dialog::{
    ButtonRole, DialogButton, DialogLogic, DialogResult, DialogSpec, DialogWidth, Finish, LogicOut,
    Value,
};
use crate::file_dialog::FileDialog;
use crate::layout::{Layout, Space, Track};
use crate::shortcut::Shortcuts;
use crate::theme::Tone;
use crate::ui::Ui;
use crate::widget::{
    Change, Constraint, Container, Cx, Event, Id, MeasureCx, Measured, PaintCx, Widget, WidgetId,
};
use crate::widgets::{
    Button, ButtonStyle, Cell, ColorButton, Column, ColumnWidth, ComboBox, KeyCapture, Label,
    SidebarStack, SpinBox, Switch, Table, TableModel, TextInput,
};
use crate::{DialogId, Rgba};

const CLOSE: u32 = 0;
const ROW_OK: u32 = 1;
const DEBOUNCE: Duration = Duration::from_millis(300);
const SHORTCUTS: &str = "Shortcuts";
const KEYS: &str = "keys.";

pub fn preferences_dialog(
    schema: &Schema,
    cfg_file: &Path,
    migrations: Migrations<'static>,
    focus: Option<&str>,
) -> DialogSpec {
    let logic = PrefsLogic {
        schema: schema.clone(),
        file: cfg_file.to_path_buf(),
        migrations,
        focus: focus.map(str::to_string),
        entries: Vec::new(),
        pages: Vec::new(),
        stack: None,
        status: None,
        debounce: None,
        dirty: Vec::new(),
        fonts: Vec::new(),
        file_pick: None,
        row_edit: None,
    };
    DialogSpec::with_logic(format!("{} preferences", schema.title()), Box::new(logic))
        .width(DialogWidth::Wide)
        .modal(false)
        .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}

#[derive(Default)]
struct Debounce {
    timer: Option<crate::TimerId>,
}

impl Widget for Debounce {
    fn measure(&mut self, _cx: &mut MeasureCx<'_>, _c: Constraint) -> Measured {
        Measured::from((0.0, 0.0))
    }

    fn paint(&mut self, _cx: &mut PaintCx<'_, '_>) {}

    fn changed(&mut self, cx: &mut Cx<'_>) {
        if let Some(t) = self.timer.take() {
            cx.cancel_timer(t);
        }
        self.timer = Some(cx.set_timer(DEBOUNCE));
    }

    fn timer(&mut self, cx: &mut Cx<'_>, _id: crate::TimerId) {
        self.timer = None;
        cx.emit(Event::Changed(cx.id));
    }
}

struct RowsModel {
    fields: Vec<Key>,
    rows: Vec<TomlTable>,
    kind: RowKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowKind {
    List,
    Map,
    Records,
}

fn plain_key(path: &str, label: &str, ty: Ty) -> Key {
    Key {
        path: path.to_string(),
        group: String::new(),
        ty,
        default: None,
        label: label.to_string(),
        help: String::new(),
        unit: String::new(),
        suggest: Vec::new(),
    }
}

fn row_shape(ty: &Ty) -> Option<(RowKind, Vec<Key>)> {
    match ty {
        Ty::List(item) => Some((
            RowKind::List,
            vec![plain_key("value", "Value", (**item).clone())],
        )),
        Ty::Map { key, value } => Some((
            RowKind::Map,
            vec![
                plain_key("key", "Name", (**key).clone()),
                plain_key("value", "Value", (**value).clone()),
            ],
        )),
        Ty::Records(fields) => Some((RowKind::Records, fields.clone())),
        _ => None,
    }
}

impl RowsModel {
    fn new(ty: &Ty, value: Option<&Toml>) -> Option<RowsModel> {
        let (kind, fields) = row_shape(ty)?;
        let mut m = RowsModel {
            fields,
            rows: Vec::new(),
            kind,
        };
        m.set(value);
        Some(m)
    }

    fn set(&mut self, value: Option<&Toml>) {
        self.rows = match (self.kind, value) {
            (RowKind::List, Some(Toml::Array(a))) => a
                .iter()
                .map(|v| TomlTable::from_iter([("value".to_string(), v.clone())]))
                .collect(),
            (RowKind::Map, Some(Toml::Table(t))) => t
                .iter()
                .map(|(k, v)| {
                    TomlTable::from_iter([
                        ("key".to_string(), Toml::String(k.clone())),
                        ("value".to_string(), v.clone()),
                    ])
                })
                .collect(),
            (RowKind::Records, Some(Toml::Array(a))) => {
                a.iter().filter_map(|v| v.as_table().cloned()).collect()
            }
            _ => Vec::new(),
        };
    }

    fn value(&self) -> Toml {
        match self.kind {
            RowKind::List => Toml::Array(
                self.rows
                    .iter()
                    .filter_map(|r| r.get("value").cloned())
                    .collect(),
            ),
            RowKind::Map => Toml::Table(
                self.rows
                    .iter()
                    .filter_map(|r| {
                        Some((r.get("key")?.as_str()?.to_string(), r.get("value")?.clone()))
                    })
                    .collect(),
            ),
            RowKind::Records => Toml::Array(self.rows.iter().cloned().map(Toml::Table).collect()),
        }
    }
}

fn show(v: &Toml) -> String {
    match v {
        Toml::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl TableModel for RowsModel {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let text = self
            .fields
            .get(column)
            .and_then(|f| self.rows.get(row)?.get(&f.path))
            .map(show)
            .unwrap_or_default();
        Cell::text(text)
    }
}

enum Ctl {
    Switch(Id<Switch>),
    Spin(Id<SpinBox>),
    Combo(Id<ComboBox>, Vec<String>),
    Text(Id<TextInput>),
    Path {
        input: Id<TextInput>,
        browse: Id<Button>,
        dir: bool,
    },
    Color(Id<ColorButton>),
    Chord(Id<KeyCapture>),
    Rows {
        table: Id<Table<RowsModel>>,
        add: Id<Button>,
        edit: Id<Button>,
        remove: Id<Button>,
    },
    Literal(Id<TextInput>),
}

impl Ctl {
    fn main(&self) -> WidgetId {
        match self {
            Ctl::Switch(i) => i.id(),
            Ctl::Spin(i) => i.id(),
            Ctl::Combo(i, _) => i.id(),
            Ctl::Text(i) | Ctl::Literal(i) => i.id(),
            Ctl::Path { input, .. } => input.id(),
            Ctl::Color(i) => i.id(),
            Ctl::Chord(i) => i.id(),
            Ctl::Rows { table, .. } => table.id(),
        }
    }

    fn typed(&self) -> bool {
        matches!(
            self,
            Ctl::Spin(_) | Ctl::Text(_) | Ctl::Path { .. } | Ctl::Literal(_)
        )
    }
}

struct Entry {
    path: String,
    ty: Ty,
    ctl: Ctl,
    reset: Option<Id<Button>>,
    help: Option<Id<Label>>,
    base_help: String,
    page: usize,
}

struct Context<'a> {
    fonts: &'a [String],
    registry: &'a Shortcuts,
}

struct Made {
    ctl: Ctl,
    reset: Option<Id<Button>>,
    help: Id<Label>,
}

fn parse_literal(text: &str) -> Option<Toml> {
    toml::from_str::<TomlTable>(&format!("v = {text}"))
        .ok()?
        .remove("v")
}

fn bounds_of(ty: &Ty) -> (f64, f64) {
    let wide = f64::from(i32::MAX);
    match ty {
        Ty::Int { min, max } => (
            min.map_or(-wide, |m| m as f64),
            max.map_or(wide, |m| m as f64),
        ),
        Ty::Float { min, max } => (min.unwrap_or(-wide), max.unwrap_or(wide)),
        _ => (-wide, wide),
    }
}

fn number_of(v: Option<&Toml>) -> f64 {
    match v {
        Some(Toml::Integer(n)) => *n as f64,
        Some(Toml::Float(f)) => *f,
        _ => 0.0,
    }
}

fn make(
    ui: &mut Ui,
    grid: WidgetId,
    key: &Key,
    value: Option<&Toml>,
    cx: &Context<'_>,
    with_reset: bool,
    nested: bool,
) -> Made {
    ui.add(grid, Label::new(key.label.clone()), Layout::default());
    let cell = ui.add(
        grid,
        Container::new(),
        Layout::column().gap(Space::Xs).grow(1.0),
    );
    let line = ui.add(cell, Container::new(), Layout::row().gap(Space::Sm));
    let grow = Layout::default().grow(1.0);
    let text_of = |v: Option<&Toml>| v.and_then(Toml::as_str).unwrap_or_default().to_string();
    let ctl = match &key.ty {
        Ty::Bool => Ctl::Switch(ui.add(
            line,
            Switch::new("", value.and_then(Toml::as_bool).unwrap_or(false)),
            Layout::default(),
        )),
        Ty::Int { .. } | Ty::Float { .. } => {
            let (min, max) = bounds_of(&key.ty);
            let is_int = matches!(key.ty, Ty::Int { .. });
            let mut spin = SpinBox::new(min, max, number_of(value));
            if is_int {
                spin = spin.step(1.0).decimals(0);
            } else {
                let step = if max - min < f64::from(i32::MAX) {
                    (max - min) / 100.0
                } else {
                    1.0
                };
                spin = spin.step(step).decimals(2);
            }
            if !key.unit.is_empty() {
                spin = spin.suffix(format!(" {}", key.unit));
            }
            Ctl::Spin(ui.add(line, spin, Layout::default()))
        }
        Ty::Choice(choices) => {
            let ids: Vec<String> = choices.iter().map(|(id, _)| id.clone()).collect();
            let labels: Vec<String> = choices.iter().map(|(_, l)| l.clone()).collect();
            let now = value.and_then(Toml::as_str);
            let at = ids.iter().position(|i| Some(i.as_str()) == now);
            Ctl::Combo(ui.add(line, ComboBox::new(labels, at), grow), ids)
        }
        Ty::Font => {
            let now = value.and_then(Toml::as_str);
            let at = cx.fonts.iter().position(|i| Some(i.as_str()) == now);
            Ctl::Combo(
                ui.add(line, ComboBox::new(cx.fonts.to_vec(), at), grow),
                cx.fonts.to_vec(),
            )
        }
        Ty::String => Ctl::Text(ui.add(line, TextInput::new().with_value(text_of(value)), grow)),
        Ty::Path { kind, .. } => {
            let input = ui.add(line, TextInput::new().with_value(text_of(value)), grow);
            let browse = ui.add(line, Button::new("Browse"), Layout::default());
            Ctl::Path {
                input,
                browse,
                dir: *kind == PathKind::Dir,
            }
        }
        Ty::Color => {
            let c = Rgba::parse(&text_of(value)).unwrap_or(Rgba::BLACK);
            Ctl::Color(ui.add(line, ColorButton::new(c).alpha(true), Layout::default()))
        }
        Ty::Chord => {
            let command = key.path.strip_prefix(KEYS).unwrap_or(&key.path);
            let kc = KeyCapture::new(text_of(value))
                .command(command)
                .registry(cx.registry.clone());
            Ctl::Chord(ui.add(line, kc, grow))
        }
        ty => match (nested, RowsModel::new(ty, value)) {
            (false, Some(model)) => {
                let columns = model
                    .fields
                    .iter()
                    .map(|f| Column::new(f.label.clone()).width(ColumnWidth::Fr(1.0)))
                    .collect();
                let table = ui.add(line, Table::new(columns, model).visible_rows(5), grow);
                let buttons = ui.add(cell, Container::new(), Layout::row().gap(Space::Sm));
                let add = ui.add(buttons, Button::new("Add"), Layout::default());
                let edit = ui.add(buttons, Button::new("Edit"), Layout::default());
                let remove = ui.add(buttons, Button::new("Remove"), Layout::default());
                Ctl::Rows {
                    table,
                    add,
                    edit,
                    remove,
                }
            }
            _ => {
                let text = value.map(ToString::to_string).unwrap_or_default();
                Ctl::Literal(ui.add(line, TextInput::new().with_value(text), grow))
            }
        },
    };
    let reset = with_reset.then(|| {
        ui.add(
            line,
            Button::new("Reset").style(ButtonStyle::Compact),
            Layout::default(),
        )
    });
    let help = ui.add(
        cell,
        Label::new(key.help.clone()).wrap(true).tone(Tone::Muted),
        Layout::default(),
    );
    if key.help.is_empty() {
        ui.set_hidden(help, true);
    }
    Made { ctl, reset, help }
}

fn read(ui: &Ui, ctl: &Ctl, ty: &Ty) -> Option<Toml> {
    Some(match ctl {
        Ctl::Switch(i) => Toml::Boolean(ui.get(*i)?.value()),
        Ctl::Spin(i) => {
            let v = ui.get(*i)?.value();
            match ty {
                Ty::Int { .. } => Toml::Integer((v + 0.5).floor() as i64),
                _ => Toml::Float(v),
            }
        }
        Ctl::Combo(i, ids) => Toml::String(ids.get(ui.get(*i)?.value()?)?.clone()),
        Ctl::Text(i) | Ctl::Path { input: i, .. } => Toml::String(ui.get(*i)?.value().to_string()),
        Ctl::Color(i) => Toml::String(ui.get(*i)?.value().hex()),
        Ctl::Chord(i) => Toml::String(ui.get(*i)?.value().to_string()),
        Ctl::Rows { table, .. } => ui.get(*table)?.model().value(),
        Ctl::Literal(i) => parse_literal(ui.get(*i)?.value())?,
    })
}

fn put(ui: &mut Ui, ctl: &Ctl, ty: &Ty, value: Option<&Toml>) {
    let text = value.and_then(Toml::as_str).unwrap_or_default().to_string();
    match ctl {
        Ctl::Switch(i) => {
            let on = value.and_then(Toml::as_bool).unwrap_or(false);
            ui.update(*i, |w| w.set_value(on));
        }
        Ctl::Spin(i) => {
            let n = number_of(value);
            ui.update(*i, |w| w.set_value(n));
        }
        Ctl::Combo(i, ids) => {
            let at = ids.iter().position(|x| *x == text);
            ui.update(*i, |w| w.set_value(at));
        }
        Ctl::Text(i) | Ctl::Path { input: i, .. } => {
            ui.update(*i, |w| w.set_value(text));
        }
        Ctl::Color(i) => {
            let c = Rgba::parse(&text).unwrap_or(Rgba::BLACK);
            ui.update(*i, |w| w.set_value(c));
        }
        Ctl::Chord(i) => {
            ui.update(*i, |w| w.set_value(text));
        }
        Ctl::Rows { table, .. } => {
            ui.update(*table, |t| {
                t.update(|m| m.set(value));
                t.refresh()
            });
        }
        Ctl::Literal(i) => {
            let t = value.map(ToString::to_string).unwrap_or_default();
            ui.update(*i, |w| w.set_value(t));
        }
    }
    let _ = ty;
}

fn has_font(ty: &Ty) -> bool {
    match ty {
        Ty::Font => true,
        Ty::List(i) => has_font(i),
        Ty::Map { key, value } => has_font(key) || has_font(value),
        Ty::Records(f) => f.iter().any(|k| has_font(&k.ty)),
        _ => false,
    }
}

fn registry_of(schema: &Schema, effective: &TomlTable) -> Shortcuts {
    let mut sc = Shortcuts::default();
    for c in schema.commands() {
        let chords = effective
            .get("keys")
            .and_then(|k| k.get(&c.name))
            .and_then(Toml::as_str)
            .unwrap_or(&c.chord);
        let scope = crate::standard::scope_of(c.scope);
        for chord in chords.split('|').map(str::trim).filter(|x| !x.is_empty()) {
            let _ = sc.bind(&c.name, chord, scope);
        }
    }
    sc
}

struct PrefsLogic {
    schema: Schema,
    file: PathBuf,
    migrations: Migrations<'static>,
    focus: Option<String>,
    entries: Vec<Entry>,
    pages: Vec<WidgetId>,
    stack: Option<Id<SidebarStack>>,
    status: Option<Id<Label>>,
    debounce: Option<Id<Debounce>>,
    dirty: Vec<usize>,
    fonts: Vec<String>,
    file_pick: Option<(DialogId, usize)>,
    row_edit: Option<(DialogId, usize, Option<usize>)>,
}

impl PrefsLogic {
    fn effective(&self) -> TomlTable {
        config::load_component::<TomlTable>(&self.schema, self.migrations).value
    }

    fn say(&self, ui: &mut Ui, message: Option<String>) {
        let Some(l) = self.status else { return };
        let text = message.unwrap_or_default();
        ui.set_hidden(l, text.is_empty());
        ui.update(l, |w| w.set_text(text));
    }

    fn index_of(&self, id: WidgetId) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.ctl.main() == id
                || e.reset.is_some_and(|r| r.id() == id)
                || match &e.ctl {
                    Ctl::Path { browse, .. } => browse.id() == id,
                    Ctl::Rows {
                        add, edit, remove, ..
                    } => [add.id(), edit.id(), remove.id()].contains(&id),
                    _ => false,
                }
        })
    }

    fn store(&mut self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let (path, ty) = (e.path.clone(), e.ty.clone());
        let Some(value) = read(ui, &e.ctl, &ty) else {
            self.say(ui, Some(format!("{path}: the text is not a valid value")));
            return;
        };
        let validate = config::schema_validator(&self.schema, self.migrations);
        let discrete = !e.ctl.typed();
        match config::set_key(&self.file, &path, value, self.schema.version(), &validate) {
            Ok(()) => self.say(ui, None),
            Err(err) => {
                self.say(ui, Some(format!("{err:#}")));
                if discrete {
                    self.refresh(ui, i);
                }
            }
        }
    }

    fn refresh(&self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let eff = self.effective();
        put(ui, &e.ctl, &e.ty, config::lookup(&eff, &e.path));
    }

    fn reset(&mut self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        match config::unset_key(&self.file, &e.path, &config::parses_as_toml) {
            Ok(_) => {
                self.say(ui, None);
                self.refresh(ui, i);
            }
            Err(err) => self.say(ui, Some(format!("{err:#}"))),
        }
    }

    fn flush(&mut self, ui: &mut Ui) {
        for i in std::mem::take(&mut self.dirty) {
            self.store(ui, i);
        }
    }

    fn mark(&mut self, ui: &mut Ui, i: usize) {
        if !self.dirty.contains(&i) {
            self.dirty.push(i);
        }
        if let Some(d) = self.debounce {
            ui.update(d, |_| Change::Paint);
        }
    }

    fn chord_notice(&self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let (Some(help), Ctl::Chord(kc)) = (e.help, &e.ctl) else {
            return;
        };
        let text = ui
            .get(*kc)
            .and_then(|k| k.conflict().map(str::to_string))
            .unwrap_or_else(|| e.base_help.clone());
        ui.set_hidden(help, text.is_empty());
        ui.update(help, |l| l.set_text(text));
    }

    fn open_row(&mut self, ui: &mut Ui, i: usize, row: Option<usize>) {
        let Some(e) = self.entries.get(i) else { return };
        let Some((_, fields)) = row_shape(&e.ty) else {
            return;
        };
        let initial = match (&e.ctl, row) {
            (Ctl::Rows { table, .. }, Some(r)) => ui
                .get(*table)
                .and_then(|t| t.model().rows.get(r).cloned())
                .unwrap_or_default(),
            _ => TomlTable::new(),
        };
        let title = e.path.clone();
        let logic = RowLogic {
            fields,
            initial,
            fonts: self.fonts.clone(),
            controls: Vec::new(),
        };
        let spec = DialogSpec::with_logic(title, Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(CLOSE, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(ROW_OK, "OK", ButtonRole::Primary));
        self.row_edit = Some((ui.open_dialog(spec), i, row));
    }

    fn selected_row(&self, ui: &Ui, i: usize) -> Option<usize> {
        match &self.entries.get(i)?.ctl {
            Ctl::Rows { table, .. } => ui.get(*table)?.cursor_row(),
            _ => None,
        }
    }

    fn row_closed(&mut self, ui: &mut Ui, i: usize, row: Option<usize>, r: &DialogResult) {
        if !r.is(ROW_OK) {
            return;
        }
        let Some(e) = self.entries.get(i) else { return };
        let (Some((_, fields)), Ctl::Rows { table, .. }) = (row_shape(&e.ty), &e.ctl) else {
            return;
        };
        let mut t = TomlTable::new();
        for f in &fields {
            if let Some(v) = r.text(&f.path).and_then(parse_literal) {
                t.insert(f.path.clone(), v);
            }
        }
        let table = *table;
        ui.update(table, |w| {
            w.update(|m| match row {
                Some(r) => {
                    if let Some(slot) = m.rows.get_mut(r) {
                        *slot = t;
                    }
                }
                None => m.rows.push(t),
            });
            w.refresh()
        });
        self.store(ui, i);
    }

    fn add_page(&mut self, ui: &mut Ui, stack: Id<SidebarStack>) -> (WidgetId, usize) {
        let m = ui.theme().metrics;
        let page = ui.add(stack, Container::new(), Layout::column().gap(Space::Md));
        let grid = ui.add(
            page,
            Container::new(),
            Layout::grid_cols(&[Track::Px(m.form_label_w), Track::Fr(1.0)]).gap(Space::Sm),
        );
        self.pages.push(page.id());
        (grid.id(), self.pages.len() - 1)
    }

    fn add_entry(
        &mut self,
        ui: &mut Ui,
        grid: WidgetId,
        page: usize,
        key: &Key,
        value: Option<&Toml>,
        registry: &Shortcuts,
    ) {
        let cx = Context {
            fonts: &self.fonts,
            registry,
        };
        let made = make(ui, grid, key, value, &cx, true, false);
        self.entries.push(Entry {
            path: key.path.clone(),
            ty: key.ty.clone(),
            ctl: made.ctl,
            reset: made.reset,
            help: Some(made.help),
            base_help: key.help.clone(),
            page,
        });
    }
}

impl DialogLogic for PrefsLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        if self.schema.keys().iter().any(|k| has_font(&k.ty)) {
            self.fonts = ui
                .env()
                .text
                .borrow_mut()
                .families()
                .into_iter()
                .map(|f| f.name)
                .collect();
        }
        let eff = self.effective();
        let registry = registry_of(&self.schema, &eff);
        let schema = self.schema.clone();
        let groups: Vec<_> = schema
            .groups()
            .iter()
            .filter(|g| schema.keys().iter().any(|k| k.group == g.id))
            .collect();
        let mut titles: Vec<String> = groups.iter().map(|g| g.title.clone()).collect();
        let shortcuts = !schema.commands().is_empty();
        if shortcuts {
            titles.push(SHORTCUTS.to_string());
        }
        let stack = ui.add(body, SidebarStack::new(titles), Layout::default().grow(1.0));
        self.stack = Some(stack);
        for g in &groups {
            let (grid, page) = self.add_page(ui, stack);
            for k in schema.keys().iter().filter(|k| k.group == g.id) {
                self.add_entry(ui, grid, page, k, config::lookup(&eff, &k.path), &registry);
            }
        }
        if shortcuts {
            let (grid, page) = self.add_page(ui, stack);
            for c in schema.commands() {
                let mut key = plain_key(&format!("{KEYS}{}", c.name), &c.label, Ty::Chord);
                key.help = c
                    .menu
                    .as_ref()
                    .map(|m| format!("Shown in the {m} menu"))
                    .unwrap_or_default();
                let value = eff.get("keys").and_then(|k| k.get(&c.name));
                self.add_entry(ui, grid, page, &key, value, &registry);
            }
        }
        self.status = Some(ui.add(
            body,
            Label::new("").wrap(true).tone(Tone::Warning),
            Layout::default(),
        ));
        if let Some(l) = self.status {
            ui.set_hidden(l, true);
        }
        self.debounce = Some(ui.add(body, Debounce::default(), Layout::default()));
        if let Some(path) = self.focus.take()
            && let Some(e) = self.entries.iter().find(|e| e.path == path)
        {
            let (page, main) = (e.page, e.ctl.main());
            ui.update(stack, |s| s.set_value(page));
            ui.set_focus(Some(main));
        }
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::Changed(id) if Some(*id) == self.debounce.map(|d| d.id()) => {
                self.flush(ui);
                LogicOut::Handled
            }
            Event::Toggled(id, _) | Event::SelectionChanged(id, _) => match self.index_of(*id) {
                Some(i) => {
                    self.store(ui, i);
                    LogicOut::Handled
                }
                None => LogicOut::Pass,
            },
            Event::Changed(id) => match self.index_of(*id) {
                Some(i) => {
                    let typed = self.entries.get(i).is_some_and(|e| e.ctl.typed());
                    if typed {
                        self.mark(ui, i);
                    } else {
                        self.store(ui, i);
                        self.chord_notice(ui, i);
                    }
                    LogicOut::Handled
                }
                None => LogicOut::Pass,
            },
            Event::Submitted(id) | Event::FocusLost(id) => match self.index_of(*id) {
                Some(i) => {
                    if self.dirty.contains(&i) {
                        self.dirty.retain(|d| *d != i);
                        self.store(ui, i);
                    }
                    LogicOut::Handled
                }
                None => LogicOut::Pass,
            },
            Event::Clicked(id) => {
                let Some(i) = self.index_of(*id) else {
                    return LogicOut::Pass;
                };
                let Some(entry) = self.entries.get(i) else {
                    return LogicOut::Handled;
                };
                let is = |b: &Id<Button>| b.id() == *id;
                match &entry.ctl {
                    _ if entry.reset.as_ref().is_some_and(is) => self.reset(ui, i),
                    Ctl::Path { browse, dir, .. } if is(browse) => {
                        let spec = if *dir {
                            FileDialog::folder()
                        } else {
                            FileDialog::open()
                        };
                        self.file_pick = Some((ui.open_file_dialog(spec), i));
                    }
                    Ctl::Rows { add, .. } if is(add) => self.open_row(ui, i, None),
                    Ctl::Rows { edit, .. } if is(edit) => {
                        if let Some(r) = self.selected_row(ui, i) {
                            self.open_row(ui, i, Some(r));
                        }
                    }
                    Ctl::Rows { table, remove, .. } if is(remove) => {
                        let table = *table;
                        if let Some(r) = self.selected_row(ui, i) {
                            ui.update(table, |w| {
                                w.update(|m| {
                                    if r < m.rows.len() {
                                        m.rows.remove(r);
                                    }
                                });
                                w.refresh()
                            });
                            self.store(ui, i);
                        }
                    }
                    _ => {}
                }
                LogicOut::Handled
            }
            Event::DialogClosed(did, r) => {
                if let Some((d, i)) = self.file_pick
                    && d == *did
                {
                    self.file_pick = None;
                    if let Some(p) = r.paths().first() {
                        let text = p.to_string_lossy().into_owned();
                        if let Some(Ctl::Path { input, .. }) = self.entries.get(i).map(|e| &e.ctl) {
                            let input = *input;
                            ui.update(input, |w| w.set_value(text));
                        }
                        self.store(ui, i);
                    }
                    return LogicOut::Handled;
                }
                if let Some((d, i, row)) = self.row_edit
                    && d == *did
                {
                    self.row_edit = None;
                    self.row_closed(ui, i, row, r);
                    return LogicOut::Handled;
                }
                LogicOut::Pass
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, _ui: &mut Ui, _button: u32) -> Finish {
        Finish::Close(Vec::new())
    }
}

struct RowLogic {
    fields: Vec<Key>,
    initial: TomlTable,
    fonts: Vec<String>,
    controls: Vec<(Key, Ctl)>,
}

impl DialogLogic for RowLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let m = ui.theme().metrics;
        let grid = ui.add(
            body,
            Container::new(),
            Layout::grid_cols(&[Track::Px(m.form_label_w), Track::Fr(1.0)]).gap(Space::Sm),
        );
        let registry = Shortcuts::default();
        let cx = Context {
            fonts: &self.fonts,
            registry: &registry,
        };
        for f in &self.fields {
            let value = self.initial.get(&f.path).or(f.default.as_ref());
            let made = make(ui, grid.id(), f, value, &cx, false, true);
            self.controls.push((f.clone(), made.ctl));
        }
        if let Some((_, c)) = self.controls.first() {
            ui.set_focus(Some(c.main()));
        }
    }

    fn event(&mut self, _ui: &mut Ui, _e: &Event) -> LogicOut {
        LogicOut::Pass
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != ROW_OK {
            return Finish::Close(Vec::new());
        }
        let values = self
            .controls
            .iter()
            .filter_map(|(k, c)| {
                Some((k.path.clone(), Value::Text(read(ui, c, &k.ty)?.to_string())))
            })
            .collect();
        Finish::Close(values)
    }
}
