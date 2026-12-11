use std::path::{Path, PathBuf};
use std::time::Duration;

use rot_core::config::{self, Migrations};
use rot_core::schema::{Applies, Key, Schema, Ty};
use toml::{Table as TomlTable, Value as Toml};

pub mod controls;

use crate::DialogId;
use crate::dialog::{
    ButtonRole, DialogButton, DialogLogic, DialogResult, DialogSpec, DialogWidth, Finish, LogicOut,
    Value,
};
use crate::fields::Field;
use crate::form::{FormFill, form_row};
use crate::layout::{Layout, Space};
use crate::shortcut::Shortcuts;
use crate::theme::Tone;
use crate::ui::Ui;
use crate::widget::{
    Change, Constraint, Container, Cx, Event, Id, MeasureCx, Measured, PaintCx, Widget, WidgetId,
};
use crate::widgets::{
    Button, Cell, Checkbox, Column, ColumnWidth, KeyCapture, Label, SidebarStack, Switch, Table,
    TableModel, TextInput,
};
use controls::{ListCtl, ListEdit, Mark, NumberCtl, NumberSpec, SubsetCtl, applies_note};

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
        advanced: Vec::new(),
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
    shown: Vec<usize>,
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
        keywords: Vec::new(),
        slider: false,
        step: None,
        presets: Vec::new(),
        never: None,
        applies: Applies::Live,
        advanced: false,
        machine: false,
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
        Ty::Records { fields, .. } => Some((RowKind::Records, fields.clone())),
        _ => None,
    }
}

impl RowsModel {
    fn new(ty: &Ty, value: Option<&Toml>) -> Option<RowsModel> {
        let (kind, fields) = row_shape(ty)?;
        let shown = match ty {
            Ty::Records { columns, .. } if !columns.is_empty() => columns
                .iter()
                .filter_map(|c| fields.iter().position(|f| &f.path == c))
                .collect(),
            _ => (0..fields.len()).collect(),
        };
        let mut m = RowsModel {
            fields,
            shown,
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
            .shown
            .get(column)
            .and_then(|i| self.fields.get(*i))
            .and_then(|f| self.rows.get(row)?.get(&f.path))
            .map(show)
            .unwrap_or_default();
        Cell::text(text)
    }
}

enum Ctl {
    Switch(Id<Switch>),
    Number(NumberCtl),
    Text(Id<TextInput>),
    Field(Field),
    Chord(Id<KeyCapture>),
    Subset(SubsetCtl),
    List(ListCtl),
    Rows {
        table: Id<Table<RowsModel>>,
        add: Id<Button>,
        edit: Id<Button>,
        remove: Id<Button>,
        up: Id<Button>,
        down: Id<Button>,
    },
    Literal(Id<TextInput>),
}

impl Ctl {
    fn main(&self) -> WidgetId {
        match self {
            Ctl::Switch(i) => i.id(),
            Ctl::Number(n) => n.main(),
            Ctl::Text(i) | Ctl::Literal(i) => i.id(),
            Ctl::Field(f) => f.main(),
            Ctl::Chord(i) => i.id(),
            Ctl::Subset(s) => s.main(),
            Ctl::List(l) => l.main(),
            Ctl::Rows { table, .. } => table.id(),
        }
    }

    fn typed(&self) -> bool {
        matches!(self, Ctl::Text(_) | Ctl::Literal(_))
    }
}

struct Entry {
    path: String,
    ty: Ty,
    ctl: Ctl,
    mark: Option<Mark>,
    row: WidgetId,
    help: Option<Id<Label>>,
    base_help: String,
    page: usize,
    advanced: bool,
    applies: Applies,
    default: String,
}

struct Context<'a> {
    registry: &'a Shortcuts,
    effective: &'a TomlTable,
}

struct Made {
    ctl: Ctl,
    mark: Option<Mark>,
    row: WidgetId,
    help: Id<Label>,
}

fn strings(v: Option<&Toml>) -> Vec<String> {
    v.and_then(Toml::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Toml::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_literal(text: &str) -> Option<Toml> {
    toml::from_str::<TomlTable>(&format!("v = {text}"))
        .ok()?
        .remove("v")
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
    let form = form_row(ui, grid, FormFill::Control);
    let titled = with_reset.then(|| Mark::title(ui, form.label, &key.label, &[]));
    if titled.is_none() {
        ui.add(form.label, Label::new(key.label.clone()), Layout::default());
    }
    let cell = form.control;
    let line = ui.add(cell, Container::new(), Layout::row().gap(Space::Sm));
    let grow = Layout::default().grow(1.0);
    let text_of = |v: Option<&Toml>| v.and_then(Toml::as_str).unwrap_or_default().to_string();
    let ctl = match &key.ty {
        Ty::Bool => Ctl::Switch(ui.add(
            line,
            Switch::new("", value.and_then(Toml::as_bool).unwrap_or(false)),
            Layout::default(),
        )),
        Ty::Int { .. } | Ty::Float { .. } => match NumberSpec::of(key) {
            Some(spec) => Ctl::Number(NumberCtl::add(ui, line, &spec, number_of(value))),
            None => Ctl::Literal(ui.add(line, TextInput::new(), grow)),
        },
        Ty::String => Ctl::Text(ui.add(line, TextInput::new().with_value(text_of(value)), grow)),
        Ty::Chord => {
            let command = key.path.strip_prefix(KEYS).unwrap_or(&key.path);
            let kc = KeyCapture::new(text_of(value))
                .command(command)
                .registry(cx.registry.clone());
            Ctl::Chord(ui.add(line, kc, grow))
        }
        Ty::Subset { from } => {
            let names = strings(config::lookup(cx.effective, from));
            Ctl::Subset(SubsetCtl::add(ui, line, &strings(value), &names))
        }
        Ty::List(item) if matches!(**item, Ty::String) => {
            Ctl::List(ListCtl::add(ui, line, &strings(value)))
        }
        ty if Field::wants(ty) => match Field::add(ui, line, ty, &text_of(value)) {
            Some(f) => Ctl::Field(f),
            None => Ctl::Literal(ui.add(line, TextInput::new(), grow)),
        },
        ty => match (nested, RowsModel::new(ty, value)) {
            (false, Some(model)) => {
                let columns = model
                    .shown
                    .iter()
                    .filter_map(|i| model.fields.get(*i))
                    .map(|f| Column::new(f.label.clone()).width(ColumnWidth::Fr(1.0)))
                    .collect();
                let table = ui.add(line, Table::new(columns, model).visible_rows(5), grow);
                let buttons = ui.add(cell, Container::new(), Layout::row().gap(Space::Sm));
                let add = ui.add(buttons, Button::new("Add"), Layout::default());
                let edit = ui.add(buttons, Button::new("Edit"), Layout::default());
                let remove = ui.add(buttons, Button::new("Remove"), Layout::default());
                let up = ui.add(buttons, Button::new("Move up"), Layout::default());
                let down = ui.add(buttons, Button::new("Move down"), Layout::default());
                Ctl::Rows {
                    table,
                    add,
                    edit,
                    remove,
                    up,
                    down,
                }
            }
            _ => {
                let text = value.map(ToString::to_string).unwrap_or_default();
                Ctl::Literal(ui.add(line, TextInput::new().with_value(text), grow))
            }
        },
    };
    let mark = titled.map(|m| m.with_reset(ui, line));
    let help_line = help_text(key);
    let help = ui.add(
        cell,
        Label::new(help_line.clone()).wrap(true).tone(Tone::Muted),
        Layout::default(),
    );
    if help_line.is_empty() {
        ui.set_hidden(help, true);
    }
    Made {
        ctl,
        mark,
        row: form.row.id(),
        help,
    }
}

fn help_text(key: &Key) -> String {
    match applies_note(key.applies) {
        Some(note) if key.help.is_empty() => note.to_string(),
        Some(note) => format!("{} {note}.", key.help),
        None => key.help.clone(),
    }
}

fn read(ui: &Ui, ctl: &Ctl, ty: &Ty) -> Option<Toml> {
    Some(match ctl {
        Ctl::Switch(i) => Toml::Boolean(ui.get(*i)?.value()),
        Ctl::Number(n) => {
            let v = n.value(ui)?;
            match ty {
                Ty::Int { .. } => Toml::Integer((v + 0.5).floor() as i64),
                _ => Toml::Float(v),
            }
        }
        Ctl::Text(i) => Toml::String(ui.get(*i)?.value().to_string()),
        Ctl::Field(f) => Toml::String(f.value(ui)?),
        Ctl::Chord(i) => Toml::String(ui.get(*i)?.value().to_string()),
        Ctl::Subset(sub) => Toml::Array(sub.value(ui).into_iter().map(Toml::String).collect()),
        Ctl::List(l) => Toml::Array(l.value(ui).into_iter().map(Toml::String).collect()),
        Ctl::Rows { table, .. } => ui.get(*table)?.model().value(),
        Ctl::Literal(i) => parse_literal(ui.get(*i)?.value())?,
    })
}

fn put(ui: &mut Ui, ctl: &Ctl, value: Option<&Toml>) {
    let text = value.and_then(Toml::as_str).unwrap_or_default().to_string();
    match ctl {
        Ctl::Switch(i) => {
            let on = value.and_then(Toml::as_bool).unwrap_or(false);
            ui.update(*i, |w| w.set_value(on));
        }
        Ctl::Number(c) => c.set(ui, number_of(value)),
        Ctl::Text(i) => {
            ui.update(*i, |w| w.set_value(text));
        }
        Ctl::Field(f) => f.set(ui, &text),
        Ctl::Chord(i) => {
            ui.update(*i, |w| w.set_value(text));
        }
        Ctl::Subset(sub) => sub.set(ui, &strings(value)),
        Ctl::List(l) => l.set(ui, &strings(value)),
        Ctl::Rows { table, .. } => {
            ui.update(*table, |t| t.update(|m| m.set(value)));
        }
        Ctl::Literal(i) => {
            let t = value.map(ToString::to_string).unwrap_or_default();
            ui.update(*i, |w| w.set_value(t));
        }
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
    advanced: Vec<(Id<Checkbox>, usize)>,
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
                || e.mark.as_ref().and_then(Mark::reset_id) == Some(id)
                || match &e.ctl {
                    Ctl::Field(f) => f.owns(id),
                    Ctl::Number(n) => n.owns(id),
                    Ctl::Subset(s) => s.owns(id),
                    Ctl::List(l) => l.owns(id),
                    Ctl::Rows {
                        add,
                        edit,
                        remove,
                        up,
                        down,
                        ..
                    } => [add.id(), edit.id(), remove.id(), up.id(), down.id()].contains(&id),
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
        let discrete = !e.ctl.typed();
        let clears = self.schema.key(&path).is_some_and(|k| k.clears(&value));
        let result = if clears {
            config::unset_key(&self.file, &path, &config::parses_as_toml).map(|_| ())
        } else {
            let validate = config::schema_validator(&self.schema, self.migrations);
            config::set_key(&self.file, &path, value, self.schema.version(), &validate)
        };
        match result {
            Ok(()) => {
                self.say(ui, None);
                self.note_applies(ui, i);
                self.sync_mark(ui, i);
            }
            Err(err) => {
                self.say(ui, Some(format!("{err:#}")));
                if discrete {
                    self.refresh(ui, i);
                }
            }
        }
    }

    fn note_applies(&self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let message = match e.applies {
            Applies::Live => return,
            Applies::Restart => format!("Restart {} to apply.", self.schema.title()),
            Applies::Login => "Log out to apply.".to_string(),
            Applies::Boot => "Restart the computer to apply.".to_string(),
        };
        self.say(ui, Some(message));
    }

    fn sync_mark(&self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let Some(mark) = &e.mark else { return };
        let eff = self.effective();
        let modified = self
            .schema
            .key(&e.path)
            .is_some_and(|k| k.differs(config::lookup(&eff, &e.path)));
        mark.set(ui, modified, &e.default);
    }

    fn refresh(&self, ui: &mut Ui, i: usize) {
        let Some(e) = self.entries.get(i) else { return };
        let eff = self.effective();
        put(ui, &e.ctl, config::lookup(&eff, &e.path));
        self.sync_mark(ui, i);
    }

    fn control_event(&mut self, ui: &mut Ui, e: &Event) -> bool {
        for i in 0..self.entries.len() {
            let Some(ctl) = self.entries.get(i).map(|x| &x.ctl) else {
                continue;
            };
            let outcome = match ctl {
                Ctl::Number(n) => n.handle(ui, e).map(|v| v.map(|_| false)),
                Ctl::Subset(s) => s.handle(e).then_some(Some(true)),
                Ctl::List(l) => l.handle(ui, e).map(|edit| match edit {
                    ListEdit::Typed => Some(false),
                    ListEdit::Removed => Some(true),
                    ListEdit::Added => None,
                }),
                _ => None,
            };
            if let Some(change) = outcome {
                match change {
                    Some(true) => self.store(ui, i),
                    Some(false) => self.mark(ui, i),
                    None => {}
                }
                return true;
            }
        }
        false
    }

    fn field_event(&self, ui: &mut Ui, e: &Event) -> Option<(usize, bool)> {
        self.entries
            .iter()
            .enumerate()
            .find_map(|(i, entry)| match &entry.ctl {
                Ctl::Field(f) => f.handle(ui, e).map(|changed| (i, changed)),
                _ => None,
            })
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
            effective: self.effective(),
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
            })
        });
        self.store(ui, i);
    }

    fn add_page(&mut self, ui: &mut Ui, stack: Id<SidebarStack>) -> (WidgetId, usize) {
        let page = ui.add(stack, Container::new(), Layout::column().gap(Space::Md));
        let grid = ui.add(page, Container::new(), Layout::column().gap(Space::Md));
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
        cx: &Context<'_>,
    ) {
        let made = make(ui, grid, key, value, cx, true, false);
        let default = key.default_text();
        if let Some(mark) = &made.mark {
            mark.set(ui, key.differs(value), &default);
        }
        if key.advanced {
            ui.set_hidden(made.row, true);
        }
        self.entries.push(Entry {
            path: key.path.clone(),
            ty: key.ty.clone(),
            ctl: made.ctl,
            mark: made.mark,
            row: made.row,
            help: Some(made.help),
            base_help: help_text(key),
            page,
            advanced: key.advanced,
            applies: key.applies,
            default,
        });
    }
}

impl DialogLogic for PrefsLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let eff = self.effective();
        let registry = registry_of(&self.schema, &eff);
        let cx = Context {
            registry: &registry,
            effective: &eff,
        };
        let schema = self.schema.clone();
        let groups: Vec<_> = schema
            .groups()
            .iter()
            .filter(|g| schema.keys().iter().any(|k| k.group == g.id && !k.machine))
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
            if schema
                .keys()
                .iter()
                .any(|k| k.group == g.id && k.advanced && !k.machine)
            {
                let show = ui.add(
                    grid,
                    Checkbox::new("Show advanced settings", false),
                    Layout::default(),
                );
                self.advanced.push((show, page));
            }
            for k in schema
                .keys()
                .iter()
                .filter(|k| k.group == g.id && !k.machine)
            {
                self.add_entry(ui, grid, page, k, config::lookup(&eff, &k.path), &cx);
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
                self.add_entry(ui, grid, page, &key, value, &cx);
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
        if let Some((i, changed)) = self.field_event(ui, e) {
            if changed {
                self.store(ui, i);
            }
            return LogicOut::Handled;
        }
        if self.control_event(ui, e) {
            return LogicOut::Handled;
        }
        if let Event::Toggled(id, on) = e
            && let Some((_, page)) = self.advanced.iter().find(|(b, _)| b.id() == *id)
        {
            let page = *page;
            for entry in self.entries.iter().filter(|x| x.page == page && x.advanced) {
                ui.set_hidden(entry.row, !*on);
            }
            return LogicOut::Handled;
        }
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
                    _ if entry.mark.as_ref().and_then(Mark::reset_id) == Some(*id) => {
                        self.reset(ui, i)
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
                                })
                            });
                            self.store(ui, i);
                        }
                    }
                    Ctl::Rows {
                        table, up, down, ..
                    } if is(up) || is(down) => {
                        let table = *table;
                        let step: isize = if is(up) { -1 } else { 1 };
                        if let Some(r) = self.selected_row(ui, i)
                            && let Some(to) = r.checked_add_signed(step)
                        {
                            let mut moved = false;
                            ui.update(table, |w| {
                                w.update(|m| {
                                    if to < m.rows.len() && r < m.rows.len() {
                                        m.rows.swap(r, to);
                                        moved = true;
                                    }
                                })
                            });
                            if moved {
                                ui.update(table, |w| w.select_row(to));
                            }
                            if moved {
                                self.store(ui, i);
                            }
                        }
                    }
                    _ => {}
                }
                LogicOut::Handled
            }
            Event::DialogClosed(did, r) => {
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
    effective: TomlTable,
    controls: Vec<(Key, Ctl)>,
}

impl DialogLogic for RowLogic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let grid = ui.add(body, Container::new(), Layout::column().gap(Space::Md));
        let registry = Shortcuts::default();
        let cx = Context {
            registry: &registry,
            effective: &self.effective,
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

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        for (_, c) in &self.controls {
            if let Ctl::Field(f) = c
                && f.handle(ui, e).is_some()
            {
                return LogicOut::Handled;
            }
        }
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
