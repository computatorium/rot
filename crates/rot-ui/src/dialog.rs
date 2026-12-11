use std::path::PathBuf;

use rot_core::schema::Ty;

use crate::fields::Field;
use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, Key, WidgetId};
use crate::widgets::{Button, ButtonStyle, Checkbox, Label, SpinBox, TagInput, TextInput};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Bool(bool),

    Index(Option<usize>),
    Number(f64),

    Paths(Vec<PathBuf>),
    List(Vec<String>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DialogResult {
    pub button: Option<u32>,
    pub values: Vec<(String, Value)>,
}

impl DialogResult {
    pub fn new(button: Option<u32>) -> DialogResult {
        DialogResult {
            button,
            values: Vec::new(),
        }
    }

    pub fn is(&self, id: u32) -> bool {
        self.button == Some(id)
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn take_text(&mut self, key: &str) -> Option<String> {
        self.values.iter_mut().find_map(|(k, v)| match v {
            Value::Text(t) if k == key => Some(std::mem::take(t)),
            _ => None,
        })
    }
    pub fn list(&self, key: &str) -> Option<&[String]> {
        match self.get(key)? {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn index(&self, key: &str) -> Option<usize> {
        match self.get(key)? {
            Value::Index(i) => *i,
            _ => None,
        }
    }
    pub fn number(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        match self.get(PATHS_KEY) {
            Some(Value::Paths(p)) => p.clone(),
            _ => Vec::new(),
        }
    }
}

pub const PATHS_KEY: &str = "paths";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicOut {
    Pass,

    Handled,

    Accept,
}

#[derive(Debug, PartialEq)]
pub enum Finish {
    Close(Vec<(String, Value)>),

    Stay,
}

pub trait DialogLogic: 'static {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, primary: Option<Id<Button>>);
    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut;
    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish;
    fn message(
        &mut self,
        _ui: &mut Ui,
        msg: crate::waker::Message,
    ) -> Option<crate::waker::Message> {
        Some(msg)
    }
}

impl Drop for DialogResult {
    fn drop(&mut self) {
        for (_, v) in &mut self.values {
            if let Value::Text(t) = v {
                crate::edit::wipe(std::mem::take(t));
            }
        }
    }
}

enum FormField {
    Text {
        key: String,
        label: String,
        value: String,
        password: bool,
        select: Option<std::ops::Range<usize>>,
    },
    Check {
        key: String,
        label: String,
        value: bool,
    },
    Tags {
        key: String,
        label: String,
        value: Vec<String>,
        suggestions: Vec<String>,
    },
    Pick {
        key: String,
        label: String,
        ty: Ty,
        value: String,
    },
    Number {
        key: String,
        label: String,
        min: f64,
        max: f64,
        value: f64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DialogId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonRole {
    Primary,

    Cancel,

    Secondary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogButton {
    pub id: u32,
    pub label: String,
    pub role: ButtonRole,
    pub destructive: bool,
}

impl DialogButton {
    pub fn new(id: u32, label: impl Into<String>, role: ButtonRole) -> DialogButton {
        DialogButton {
            id,
            label: label.into(),
            role,
            destructive: false,
        }
    }

    pub fn destructive(mut self) -> DialogButton {
        self.destructive = true;
        self
    }
}

pub type BodyBuilder = Box<dyn FnOnce(&mut Ui, WidgetId)>;

pub enum DialogBody {
    Text(String),

    Custom(BodyBuilder),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogWidth {
    Narrow,
    #[default]
    Normal,
    Wide,
}

impl DialogWidth {
    pub fn resolve(self, metrics: &crate::theme::Metrics) -> f32 {
        match self {
            DialogWidth::Narrow => metrics.dialog_narrow,
            DialogWidth::Normal => metrics.dialog_normal,
            DialogWidth::Wide => metrics.dialog_wide,
        }
    }
}

pub struct DialogSpec {
    pub title: String,
    pub body: DialogBody,
    fields: Vec<FormField>,
    logic: Option<Box<dyn DialogLogic>>,
    pub buttons: Vec<DialogButton>,

    pub width: DialogWidth,

    pub modal: bool,
}

impl DialogSpec {
    pub fn new(title: impl Into<String>, body: DialogBody) -> DialogSpec {
        DialogSpec {
            title: title.into(),
            body,
            fields: Vec::new(),
            logic: None,
            buttons: Vec::new(),
            width: DialogWidth::default(),
            modal: true,
        }
    }

    pub fn with_logic(title: impl Into<String>, logic: Box<dyn DialogLogic>) -> DialogSpec {
        let mut s = DialogSpec::new(title, DialogBody::Custom(Box::new(|_, _| {})));
        s.logic = Some(logic);
        s
    }
    pub fn button(mut self, b: DialogButton) -> DialogSpec {
        self.buttons.push(b);
        self
    }
    pub fn width(mut self, w: DialogWidth) -> DialogSpec {
        self.width = w;
        self
    }

    pub fn width_in(&self, metrics: &crate::theme::Metrics) -> f32 {
        self.width.resolve(metrics)
    }
    pub fn modal(mut self, modal: bool) -> DialogSpec {
        self.modal = modal;
        self
    }

    pub fn text_field(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
    ) -> DialogSpec {
        self.fields.push(FormField::Text {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            password: false,
            select: None,
        });
        self
    }

    pub fn text_field_selected(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        value: impl Into<String>,
        select: std::ops::Range<usize>,
    ) -> DialogSpec {
        self.fields.push(FormField::Text {
            key: key.into(),
            label: label.into(),
            value: value.into(),
            password: false,
            select: Some(select),
        });
        self
    }

    pub fn password_field(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
    ) -> DialogSpec {
        self.fields.push(FormField::Text {
            key: key.into(),
            label: label.into(),
            value: String::new(),
            password: true,
            select: None,
        });
        self
    }
    pub fn tags_field(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        value: Vec<String>,
        suggestions: Vec<String>,
    ) -> DialogSpec {
        self.fields.push(FormField::Tags {
            key: key.into(),
            label: label.into(),
            value,
            suggestions,
        });
        self
    }

    pub fn check_field(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        value: bool,
    ) -> DialogSpec {
        self.fields.push(FormField::Check {
            key: key.into(),
            label: label.into(),
            value,
        });
        self
    }

    pub fn number_field(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        range: std::ops::RangeInclusive<f64>,
        value: f64,
    ) -> DialogSpec {
        self.fields.push(FormField::Number {
            key: key.into(),
            label: label.into(),
            min: *range.start(),
            max: *range.end(),
            value,
        });
        self
    }

    pub fn pick_field(
        mut self,
        key: impl Into<String>,
        label: impl Into<String>,
        ty: Ty,
        value: impl Into<String>,
    ) -> DialogSpec {
        self.fields.push(FormField::Pick {
            key: key.into(),
            label: label.into(),
            ty,
            value: value.into(),
        });
        self
    }
}

pub const MESSAGE_CONFIRM: u32 = 1;
pub const MESSAGE_CANCEL: u32 = 0;

pub struct MessageDialog {
    title: String,
    summary: String,
    changes: Vec<String>,
    confirm: String,
    cancel: String,
    destructive: bool,
}

impl MessageDialog {
    pub fn confirm(
        title: impl Into<String>,
        summary: impl Into<String>,
        action: impl Into<String>,
    ) -> MessageDialog {
        MessageDialog {
            title: title.into(),
            summary: summary.into(),
            changes: Vec::new(),
            confirm: action.into(),
            cancel: "Cancel".into(),
            destructive: false,
        }
    }

    pub fn destructive(mut self) -> MessageDialog {
        self.destructive = true;
        self
    }

    pub fn change(mut self, line: impl Into<String>) -> MessageDialog {
        self.changes.push(line.into());
        self
    }
    pub fn cancel_label(mut self, l: impl Into<String>) -> MessageDialog {
        self.cancel = l.into();
        self
    }

    pub fn spec(self) -> DialogSpec {
        let (summary, changes) = (self.summary, self.changes);
        let body: BodyBuilder = Box::new(move |ui, body| {
            ui.add(body, Label::new(summary).wrap(true), Layout::default());
            for c in changes {
                ui.add(
                    body,
                    Label::new(format!("\u{2022} {c}")).wrap(true),
                    Layout::default(),
                );
            }
        });
        DialogSpec::new(self.title, DialogBody::Custom(body))
            .button(DialogButton::new(
                MESSAGE_CANCEL,
                self.cancel,
                ButtonRole::Cancel,
            ))
            .button({
                let b = DialogButton::new(MESSAGE_CONFIRM, self.confirm, ButtonRole::Primary);
                if self.destructive { b.destructive() } else { b }
            })
    }
}

pub const DISCARD_CANCEL: u32 = 0;
pub const DISCARD_SAVE: u32 = 1;
pub const DISCARD_DISCARD: u32 = 2;

pub fn confirm_discard(names: &[String]) -> DialogSpec {
    let names = names.to_vec();
    let summary = if names.len() == 1 {
        "This document has changes that are not saved. If you do not save them, they will be lost."
    } else {
        "These documents have changes that are not saved. If you do not save them, they will be lost."
    };
    DialogSpec::new(
        "Save changes?",
        DialogBody::Custom(Box::new(move |ui, body| {
            ui.add(body, Label::new(summary).wrap(true), Layout::default());
            for n in names {
                ui.add(
                    body,
                    Label::new(format!("\u{2022} {n}")).wrap(true),
                    Layout::default(),
                );
            }
        })),
    )
    .button(DialogButton::new(DISCARD_DISCARD, "Discard", ButtonRole::Secondary).destructive())
    .button(DialogButton::new(
        DISCARD_CANCEL,
        "Cancel",
        ButtonRole::Cancel,
    ))
    .button(DialogButton::new(DISCARD_SAVE, "Save", ButtonRole::Primary))
}

#[derive(Debug, PartialEq)]
pub enum DialogOut {
    Close(DialogResult),

    Forward(Event),
}

pub struct DialogState {
    buttons: Vec<(Id<Button>, DialogButton)>,
    picks: Vec<(String, Field)>,
    logic: Option<Box<dyn DialogLogic>>,
}

impl DialogState {
    pub fn build(spec: DialogSpec, ui: &mut Ui) -> DialogState {
        let root = ui.root();
        ui.set_layout(
            root,
            Layout::column()
                .pad(Space::Lg)
                .gap(Space::Lg)
                .align(Align::Stretch),
        );
        let body = ui.add(root, Container::new(), Layout::scroll().gap(Space::Sm));
        let row = ui.add(root, Container::new(), Layout::row().gap(Space::Sm));
        let mut ordered: Vec<&DialogButton> = Vec::new();
        for role in [
            ButtonRole::Secondary,
            ButtonRole::Cancel,
            ButtonRole::Primary,
        ] {
            ordered.extend(spec.buttons.iter().filter(|b| b.role == role));
        }
        let mut buttons = Vec::new();
        let mut spacer_done = false;
        for b in ordered {
            if b.role != ButtonRole::Secondary && !spacer_done {
                ui.add(row, Container::new(), Layout::row().grow(1.0));
                spacer_done = true;
            }
            let style = if b.destructive {
                ButtonStyle::Destructive
            } else {
                ButtonStyle::Standard
            };
            let id = ui.add(
                row,
                Button::new(b.label.clone()).style(style),
                Layout::default(),
            );
            buttons.push((id, b.clone()));
        }
        let primary = buttons
            .iter()
            .find(|(_, b)| b.role == ButtonRole::Primary)
            .or(buttons.first());
        let safe = match primary {
            Some((_, b)) if b.destructive => buttons
                .iter()
                .find(|(_, b)| b.role == ButtonRole::Cancel)
                .or(primary),
            other => other,
        };
        if let Some((id, _)) = safe {
            ui.set_focus(Some(id.id()));
        }
        let mut logic = spec.logic;
        match spec.body {
            DialogBody::Text(t) => {
                ui.add(body, Label::new(t).wrap(true), Layout::default());
            }
            DialogBody::Custom(f) => f(ui, body.id()),
        }
        if let Some(l) = logic.as_mut() {
            l.build(ui, body.id(), primary.map(|(id, _)| *id));
        }
        let mut first = None;
        let mut picks = Vec::new();
        for f in spec.fields {
            match f {
                FormField::Text {
                    key,
                    label,
                    value,
                    password,
                    select,
                } => {
                    ui.add(body, Label::new(label), Layout::default());
                    let mut t = if password {
                        TextInput::password()
                    } else {
                        TextInput::new()
                    };
                    t.set_value(value);
                    if let Some(r) = select {
                        t.select(r);
                    }
                    let id = ui.add(body, t, Layout::default());
                    ui.set_name(id, key);
                    first.get_or_insert(id.id());
                }
                FormField::Pick {
                    key,
                    label,
                    ty,
                    value,
                } => {
                    ui.add(body, Label::new(label), Layout::default());
                    let row = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
                    if let Some(field) = Field::add(ui, row, &ty, &value) {
                        first.get_or_insert(field.main());
                        picks.push((key, field));
                    }
                }
                FormField::Number {
                    key,
                    label,
                    min,
                    max,
                    value,
                } => {
                    ui.add(body, Label::new(label), Layout::default());
                    let id = ui.add(
                        body,
                        SpinBox::new(min, max, value).step(1.0).decimals(0),
                        Layout::default(),
                    );
                    ui.set_name(id, key);
                    first.get_or_insert(id.id());
                }
                FormField::Tags {
                    key,
                    label,
                    value,
                    suggestions,
                } => {
                    ui.add(body, Label::new(label), Layout::default());
                    let mut t = TagInput::new();
                    t.set_value(value);
                    t.set_suggestions(suggestions);
                    let id = ui.add(body, t, Layout::default());
                    ui.set_name(id, key);
                    first.get_or_insert(id.id());
                }
                FormField::Check { key, label, value } => {
                    let id = ui.add(body, Checkbox::new(label, value), Layout::default());
                    ui.set_name(id, key);
                    first.get_or_insert(id.id());
                }
            }
        }
        if first.is_some() {
            ui.set_focus(first);
        }
        DialogState {
            buttons,
            picks,
            logic,
        }
    }

    fn id_of(&self, role: ButtonRole) -> Option<u32> {
        self.buttons
            .iter()
            .find(|(_, b)| b.role == role)
            .map(|(_, b)| b.id)
    }

    fn close(&mut self, ui: &mut Ui, button: Option<u32>) -> Option<DialogOut> {
        let cancel = button.is_some() && button == self.id_of(ButtonRole::Cancel);
        let mut values = if cancel { Vec::new() } else { ui.form_values() };
        if !cancel {
            for (key, field) in &self.picks {
                if let Some(v) = field.value(ui) {
                    values.push((key.clone(), Value::Text(v)));
                }
            }
        }
        if let (Some(b), false, Some(l)) = (button, cancel, self.logic.as_mut()) {
            match l.finish(ui, b) {
                Finish::Stay => return None,
                Finish::Close(more) => values.extend(more),
            }
        }
        Some(DialogOut::Close(DialogResult { button, values }))
    }

    pub fn message(
        &mut self,
        ui: &mut Ui,
        msg: crate::waker::Message,
    ) -> Option<crate::waker::Message> {
        match self.logic.as_mut() {
            Some(l) => l.message(ui, msg),
            None => Some(msg),
        }
    }

    pub fn event(&mut self, ui: &mut Ui, e: Event) -> Option<DialogOut> {
        if let Some(l) = self.logic.as_mut() {
            match l.event(ui, &e) {
                LogicOut::Handled => return None,
                LogicOut::Accept => {
                    let p = self.id_of(ButtonRole::Primary);
                    return p.and_then(|id| self.close(ui, Some(id)));
                }
                LogicOut::Pass => {}
            }
        }
        for (_, field) in &self.picks {
            if field.handle(ui, &e).is_some() {
                return None;
            }
        }
        match e {
            Event::Clicked(w) => match self.buttons.iter().find(|(id, _)| w == *id) {
                Some((_, b)) => {
                    let id = b.id;
                    self.close(ui, Some(id))
                }
                None => Some(DialogOut::Forward(Event::Clicked(w))),
            },
            Event::Cancel | Event::CloseRequested => {
                let c = self.id_of(ButtonRole::Cancel);
                self.close(ui, c)
            }
            Event::Key(k) if k.key == Key::Enter && k.mods == Default::default() => {
                let p = self
                    .buttons
                    .iter()
                    .find(|(_, b)| b.role == ButtonRole::Primary && !b.destructive)
                    .map(|(_, b)| b.id);
                p.and_then(|id| self.close(ui, Some(id)))
            }
            Event::Submitted(_) => {
                let p = self.id_of(ButtonRole::Primary);
                p.and_then(|id| self.close(ui, Some(id)))
            }
            Event::Key(_) => None,
            other => Some(DialogOut::Forward(other)),
        }
    }
}
