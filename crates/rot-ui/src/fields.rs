use std::cell::{Cell, RefCell};
use std::path::Path;

use rot_core::schema::{PathKind, Ty, parse_time};

use crate::dialog::DialogResult;
use crate::file_dialog::FileDialog;
use crate::layout::{Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, WidgetId};
use crate::widgets::{
    Button, ButtonStyle, Checkbox, ColorButton, ComboBox, FontPicker, Label, SpinBox,
};
use crate::{DialogId, Rgba};

const PICK_FILE: &str = "Choose a file\u{2026}";
const PICK_FOLDER: &str = "Choose a folder\u{2026}";
const CLEAR: &str = "Clear";
const FILTER_NAME: &str = "Supported files";
const NOT_INSTALLED: &str = "not in the list";
const CURRENT: &str = "current";
const HOURS: f64 = 23.0;
const MINUTES: f64 = 59.0;

pub struct Names {
    combo: Id<ComboBox>,
    ids: Vec<String>,
}

impl Names {
    fn add(
        ui: &mut Ui,
        parent: WidgetId,
        entries: Vec<(String, String)>,
        named: Option<&(String, String)>,
        value: &str,
        stale: &str,
    ) -> Names {
        let mut all: Vec<(String, String)> = named.cloned().into_iter().collect();
        all.extend(entries);
        let known = all.iter().any(|(id, _)| id == value);
        if !known && !value.is_empty() {
            all.push((value.to_string(), format!("{value} ({stale})")));
        }
        let at = all.iter().position(|(id, _)| id == value);
        let (ids, labels): (Vec<String>, Vec<String>) = all.into_iter().unzip();
        let combo = ui.add(
            parent,
            ComboBox::new(labels, at),
            Layout::default().grow(1.0),
        );
        Names { combo, ids }
    }

    fn value(&self, ui: &Ui) -> Option<String> {
        let i = ui.get(self.combo)?.value()?;
        self.ids.get(i).cloned()
    }

    fn set(&self, ui: &mut Ui, value: &str) {
        let at = self.ids.iter().position(|i| i == value);
        ui.update(self.combo, |w| w.set_value(at));
    }
}

pub struct PathField {
    pick: Id<Button>,
    clear: Id<Button>,
    value: RefCell<String>,
    dir: bool,
    extensions: Vec<String>,
    unset: Option<String>,
    pending: Cell<Option<DialogId>>,
}

impl PathField {
    fn add(
        ui: &mut Ui,
        parent: WidgetId,
        kind: PathKind,
        extensions: &[String],
        unset: Option<&String>,
        value: &str,
    ) -> PathField {
        let dir = kind == PathKind::Dir;
        let pick = ui.add(
            parent,
            Button::new(String::new()),
            Layout::default().grow(1.0),
        );
        let clear = ui.add(
            parent,
            Button::new(CLEAR).style(ButtonStyle::Compact),
            Layout::default(),
        );
        let field = PathField {
            pick,
            clear,
            value: RefCell::new(String::new()),
            dir,
            extensions: extensions.to_vec(),
            unset: unset.cloned(),
            pending: Cell::new(None),
        };
        field.show(ui, value);
        field
    }

    fn show(&self, ui: &mut Ui, value: &str) {
        *self.value.borrow_mut() = value.to_string();
        let label = if value.is_empty() {
            self.unset
                .clone()
                .unwrap_or_else(|| if self.dir { PICK_FOLDER } else { PICK_FILE }.to_string())
        } else {
            Path::new(value)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(value)
                .to_string()
        };
        ui.update(self.pick, |b| b.set_label(label));
        let tip = (!value.is_empty()).then(|| value.to_string());
        ui.set_tooltip(self.pick, tip);
        ui.set_hidden(self.clear, value.is_empty() || self.unset.is_none());
    }

    fn open(&self, ui: &mut Ui) {
        let current = self.value.borrow().clone();
        let mut spec = if self.dir {
            FileDialog::folder()
        } else {
            FileDialog::open()
        };
        if let Some(parent) = Path::new(&current)
            .parent()
            .filter(|p| !current.is_empty() && p.is_dir())
        {
            spec = spec.start(parent);
        }
        if !self.extensions.is_empty() {
            let patterns: Vec<String> = self.extensions.iter().map(|e| format!("*.{e}")).collect();
            let refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
            spec = spec.filter(FILTER_NAME, &refs);
        }
        self.pending.set(Some(ui.open_file_dialog(spec)));
    }
}

pub struct ColorField {
    button: Id<ColorButton>,
    named: Option<(Id<Checkbox>, String)>,
}

impl ColorField {
    fn add(
        ui: &mut Ui,
        parent: WidgetId,
        named: Option<&(String, String)>,
        value: &str,
    ) -> ColorField {
        let colour = shown_colour(ui, value);
        let button = ui.add(
            parent,
            ColorButton::new(colour).alpha(true),
            Layout::default(),
        );
        let named = named.map(|(id, label)| {
            let on = id == value;
            let check = ui.add(parent, Checkbox::new(label.clone(), on), Layout::default());
            ui.set_disabled(button, on);
            (check, id.clone())
        });
        ColorField { button, named }
    }

    fn value(&self, ui: &Ui) -> Option<String> {
        if let Some((check, id)) = &self.named
            && ui.get(*check)?.value()
        {
            return Some(id.clone());
        }
        Some(ui.get(self.button)?.value().hex())
    }

    fn set(&self, ui: &mut Ui, value: &str) {
        let on = self.named.as_ref().is_some_and(|(_, id)| id == value);
        if let Some((check, _)) = &self.named {
            ui.update(*check, |w| w.set_value(on));
        }
        ui.set_disabled(self.button, on);
        let shown = shown_colour(ui, value);
        ui.update(self.button, |w| w.set_value(shown));
    }
}

fn shown_colour(ui: &Ui, value: &str) -> Rgba {
    let roles = &ui.theme().tokens.colors;
    Rgba::parse(value)
        .ok()
        .or_else(|| roles.setting(value))
        .unwrap_or(roles.accent)
}

pub struct TimeField {
    hour: Id<SpinBox>,
    minute: Id<SpinBox>,
}

impl TimeField {
    fn add(ui: &mut Ui, parent: WidgetId, value: &str) -> TimeField {
        let (h, m) = parse_time(value).unwrap_or_default();
        let row = ui.add(parent, Container::new(), Layout::row().gap(Space::Xs));
        let hour = ui.add(
            row,
            SpinBox::new(0.0, HOURS, f64::from(h)).step(1.0).decimals(0),
            Layout::default(),
        );
        ui.add(row, Label::new(":"), Layout::default());
        let minute = ui.add(
            row,
            SpinBox::new(0.0, MINUTES, f64::from(m))
                .step(1.0)
                .decimals(0),
            Layout::default(),
        );
        TimeField { hour, minute }
    }

    fn value(&self, ui: &Ui) -> Option<String> {
        let h = ui.get(self.hour)?.value();
        let m = ui.get(self.minute)?.value();
        Some(format!(
            "{:02}:{:02}",
            rot_base::round_step(h, 1.0) as i64,
            rot_base::round_step(m, 1.0) as i64
        ))
    }

    fn set(&self, ui: &mut Ui, value: &str) {
        let (h, m) = parse_time(value).unwrap_or_default();
        ui.update(self.hour, |w| w.set_value(f64::from(h)));
        ui.update(self.minute, |w| w.set_value(f64::from(m)));
    }
}

pub enum Field {
    Names(Names),
    Path(PathField),
    Color(ColorField),
    Time(TimeField),
    Font(Id<FontPicker>),
}

impl Field {
    pub fn wants(ty: &Ty) -> bool {
        matches!(
            ty,
            Ty::Path { .. }
                | Ty::Color { .. }
                | Ty::Font { .. }
                | Ty::Pick { .. }
                | Ty::Time
                | Ty::Choice(_)
        )
    }

    pub fn add(ui: &mut Ui, parent: impl Into<WidgetId>, ty: &Ty, value: &str) -> Option<Field> {
        let parent = parent.into();
        Some(match ty {
            Ty::Choice(choices) => Field::Names(Names::add(
                ui,
                parent,
                choices.clone(),
                None,
                value,
                CURRENT,
            )),
            Ty::Font { mono } => Field::Font(ui.add(
                parent,
                FontPicker::new(value).monospace(*mono),
                Layout::default().grow(1.0),
            )),
            Ty::Pick { source, named } => Field::Names(Names::add(
                ui,
                parent,
                rot_desktop::sources::options(*source),
                named.as_ref(),
                value,
                NOT_INSTALLED,
            )),
            Ty::Path {
                kind,
                extensions,
                unset,
            } => Field::Path(PathField::add(
                ui,
                parent,
                *kind,
                extensions,
                unset.as_ref(),
                value,
            )),
            Ty::Color { named } => Field::Color(ColorField::add(ui, parent, named.as_ref(), value)),
            Ty::Time => Field::Time(TimeField::add(ui, parent, value)),
            _ => return None,
        })
    }

    pub fn main(&self) -> WidgetId {
        match self {
            Field::Names(n) => n.combo.id(),
            Field::Path(p) => p.pick.id(),
            Field::Color(c) => c.button.id(),
            Field::Time(t) => t.hour.id(),
            Field::Font(f) => f.id(),
        }
    }

    pub fn owns(&self, id: WidgetId) -> bool {
        match self {
            Field::Names(n) => n.combo.id() == id,
            Field::Path(p) => p.pick.id() == id || p.clear.id() == id,
            Field::Color(c) => {
                c.button.id() == id || c.named.as_ref().is_some_and(|(k, _)| k.id() == id)
            }
            Field::Time(t) => t.hour.id() == id || t.minute.id() == id,
            Field::Font(f) => f.id() == id,
        }
    }

    pub fn value(&self, ui: &Ui) -> Option<String> {
        match self {
            Field::Names(n) => n.value(ui),
            Field::Path(p) => Some(p.value.borrow().clone()),
            Field::Color(c) => c.value(ui),
            Field::Time(t) => t.value(ui),
            Field::Font(f) => ui.get(*f).map(|p| p.value().to_string()),
        }
    }

    pub fn set(&self, ui: &mut Ui, value: &str) {
        match self {
            Field::Names(n) => n.set(ui, value),
            Field::Path(p) => p.show(ui, value),
            Field::Color(c) => c.set(ui, value),
            Field::Time(t) => t.set(ui, value),
            Field::Font(f) => {
                ui.update(*f, |p| p.set_value(value));
            }
        }
    }

    pub fn handle(&self, ui: &mut Ui, e: &Event) -> Option<bool> {
        match (self, e) {
            (Field::Names(n), Event::SelectionChanged(id, _)) if *id == n.combo.id() => Some(true),
            (Field::Path(p), Event::Clicked(id)) if *id == p.pick.id() => {
                p.open(ui);
                Some(false)
            }
            (Field::Path(p), Event::Clicked(id)) if *id == p.clear.id() => {
                p.show(ui, "");
                Some(true)
            }
            (Field::Path(p), Event::DialogClosed(did, r)) if p.pending.get() == Some(*did) => {
                p.pending.set(None);
                Some(picked(p, ui, r))
            }
            (Field::Color(c), Event::Toggled(id, _))
                if c.named.as_ref().is_some_and(|(k, _)| k.id() == *id) =>
            {
                let on = c
                    .named
                    .as_ref()
                    .and_then(|(k, _)| ui.get(*k))
                    .is_some_and(|k| k.value());
                ui.set_disabled(c.button, on);
                Some(true)
            }
            (Field::Color(c), Event::Changed(id)) if *id == c.button.id() => Some(true),
            (Field::Font(f), Event::Changed(id)) if *id == f.id() => Some(true),
            (Field::Time(t), Event::Changed(id)) if *id == t.hour.id() || *id == t.minute.id() => {
                Some(true)
            }
            _ => None,
        }
    }
}

fn picked(p: &PathField, ui: &mut Ui, r: &DialogResult) -> bool {
    match r.paths().first() {
        Some(path) => {
            p.show(ui, &path.to_string_lossy());
            true
        }
        None => false,
    }
}
