//! Dialogs: modal windows with a standard button row.
//!
//! A dialog is a separate `xdg_toplevel` (parent set to the app window,
//! modal through `xdg-dialog-v1` where the compositor offers it; the toolkit
//! also stops delivering input to the parent while a modal dialog is open,
//! so the hint is a courtesy, not the mechanism). Its content is a small
//! [`Ui`]: the body the app supplies plus the button row built here.
//!
//! Button row convention: secondary actions on the left, then Cancel and
//! the primary action on the right (`[Secondary…] ·· [Cancel] [Primary]`).
//! Enter triggers the primary button (unless a button or text field has
//! focus and uses it itself), Esc and the window's close button trigger
//! Cancel. The app opens a dialog with [`Ui::open_dialog`] (or
//! [`Ui::open_dialog_tagged`] to get its own context back with the answer)
//! and gets [`Event::DialogClosed`] with a [`DialogResult`]: the button and
//! the values of every named field ([`DialogSpec::text_field`] and friends,
//! or [`Ui::set_name`] on widgets of a custom body). Events of widgets in a
//! custom body arrive as [`Event::Dialog`].

use std::path::PathBuf;

use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, Key, WidgetId};
use crate::widgets::{Button, Checkbox, Label, TextInput};

/// The value of a form widget ([`crate::Widget::form_value`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Bool(bool),
    /// Selected entry (combo box, radio group).
    Index(Option<usize>),
    Number(f64),
    /// Chosen files or folders (the file dialog).
    Paths(Vec<PathBuf>),
}

/// How a dialog ended: the button (`None` if closed without one) and the
/// values of its named fields. Text values are overwritten when the result
/// is dropped (passwords); take them with [`DialogResult::take_text`].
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
    /// Ended with button `id`.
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
    /// Move a text value out (secrets: the caller wipes it after use).
    pub fn take_text(&mut self, key: &str) -> Option<String> {
        self.values.iter_mut().find_map(|(k, v)| match v {
            Value::Text(t) if k == key => Some(std::mem::take(t)),
            _ => None,
        })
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
    /// The files or folders a file dialog ended with (empty when it was
    /// cancelled).
    pub fn paths(&self) -> Vec<PathBuf> {
        match self.get(PATHS_KEY) {
            Some(Value::Paths(p)) => p.clone(),
            _ => Vec::new(),
        }
    }
}

/// The key of a file dialog's [`Value::Paths`] in its result.
pub const PATHS_KEY: &str = "paths";

/// What a dialog's logic did with an event ([`DialogLogic::event`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogicOut {
    /// Not the logic's: the standard handling (buttons, Enter, Esc).
    Pass,
    /// Taken; nothing else happens.
    Handled,
    /// Act as if the primary button was pressed (Enter on a file).
    Accept,
}

/// What a dialog's logic decided when a button other than Cancel was pressed
/// ([`DialogLogic::finish`]).
#[derive(Debug, PartialEq)]
pub enum Finish {
    /// Close with these values (in addition to the named fields').
    Close(Vec<(String, Value)>),
    /// Keep the dialog open (it asked a question or showed a problem).
    Stay,
}

/// The behaviour of a dialog whose body is more than a form: it builds the
/// body, sees every event of the dialog's Ui before the standard handling,
/// and decides whether the primary button may close it.
pub trait DialogLogic: 'static {
    /// Fill `body`; `primary` is the primary button (to enable, disable or
    /// relabel it).
    fn build(&mut self, ui: &mut Ui, body: WidgetId, primary: Option<Id<Button>>);
    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut;
    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish;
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

/// A field of a form dialog (see [`DialogSpec::text_field`]).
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
}

/// Identifies one open dialog (returned by [`Ui::open_dialog`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DialogId(pub(crate) u32);

/// What a button means; decides its place in the row and the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonRole {
    /// Right-most; Enter.
    Primary,
    /// Left of the primary; Esc and the close button.
    Cancel,
    /// Left side of the row.
    Secondary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogButton {
    /// Returned in [`Event::DialogClosed`].
    pub id: u32,
    pub label: String,
    pub role: ButtonRole,
}

impl DialogButton {
    pub fn new(id: u32, label: impl Into<String>, role: ButtonRole) -> DialogButton {
        DialogButton {
            id,
            label: label.into(),
            role,
        }
    }
}

// ROT-GAP(ui-dialogs): no colour/font pickers (`FileDialog` is built).
/// Fills the body container of a dialog.
pub type BodyBuilder = Box<dyn FnOnce(&mut Ui, WidgetId)>;

pub enum DialogBody {
    /// Wrapped plain text.
    Text(String),
    /// App-built widgets under the given container; focus set here wins
    /// over the default (the primary button).
    Custom(BodyBuilder),
}

/// A dialog's width as a design token: [`Metrics::dialog_narrow`] for a
/// prompt, `dialog_normal` for a form, `dialog_wide` for a list or table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogWidth {
    Narrow,
    #[default]
    Normal,
    Wide,
}

impl DialogWidth {
    /// The logical width of this token under `metrics`.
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
    /// Width token; the height follows the content
    /// ([`DialogSpec::width_in`]).
    pub width: DialogWidth,
    /// Block the parent while open (xdg-dialog modal hint + input gate).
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
    /// A dialog driven by `logic` (its body is built by the logic).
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
    /// The width this dialog opens at under `metrics`.
    pub fn width_in(&self, metrics: &crate::theme::Metrics) -> f32 {
        self.width.resolve(metrics)
    }
    pub fn modal(mut self, modal: bool) -> DialogSpec {
        self.modal = modal;
        self
    }
    /// A labelled text field under the body; its text is the value `key`
    /// of the [`DialogResult`]. The first field gets the focus.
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
    /// [`DialogSpec::text_field`] with this byte range of the text selected
    /// (a file name without its extension).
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
    /// A masked field (see [`TextInput::password`]).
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
}

/// Button ids used by [`MessageDialog`].
pub const MESSAGE_CONFIRM: u32 = 1;
pub const MESSAGE_CANCEL: u32 = 0;

/// A confirmation that names exactly what changes: a summary sentence, one
/// line per change, and a primary button labelled with the action itself
/// ("Delete 3 files", never "OK").
pub struct MessageDialog {
    title: String,
    summary: String,
    changes: Vec<String>,
    confirm: String,
    cancel: String,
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
        }
    }
    /// One concrete effect ("Delete /home/me/old.iso (4.2 GiB)").
    pub fn change(mut self, line: impl Into<String>) -> MessageDialog {
        self.changes.push(line.into());
        self
    }
    pub fn cancel_label(mut self, l: impl Into<String>) -> MessageDialog {
        self.cancel = l.into();
        self
    }
    /// Result ids: [`MESSAGE_CONFIRM`] or [`MESSAGE_CANCEL`].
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
            .button(DialogButton::new(
                MESSAGE_CONFIRM,
                self.confirm,
                ButtonRole::Primary,
            ))
    }
}

/// What the platform layer does after feeding a dialog's event through
/// [`DialogState::event`].
#[derive(Debug, PartialEq)]
pub enum DialogOut {
    /// Close the dialog: the button that ended it and the field values.
    Close(DialogResult),
    /// Pass an event of the custom body on to the app.
    Forward(Event),
}

/// Behaviour of one open dialog's Ui.
pub struct DialogState {
    buttons: Vec<(Id<Button>, DialogButton)>,
    logic: Option<Box<dyn DialogLogic>>,
}

impl DialogState {
    /// Populate `ui` (a fresh Ui) with body and button row.
    pub fn build(spec: DialogSpec, ui: &mut Ui) -> DialogState {
        let root = ui.root();
        ui.set_layout(
            root,
            Layout::column()
                .pad(Space::Lg)
                .gap(Space::Lg)
                .align(Align::Stretch),
        );
        let body = ui.add(
            root,
            Container::new(),
            Layout::column().gap(Space::Sm).grow(1.0),
        );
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
            let id = ui.add(row, Button::new(b.label.clone()), Layout::default());
            buttons.push((id, b.clone()));
        }
        let primary = buttons
            .iter()
            .find(|(_, b)| b.role == ButtonRole::Primary)
            .or(buttons.first());
        if let Some((id, _)) = primary {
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
        DialogState { buttons, logic }
    }

    /// The button with this id (tests of dialogs with logic).

    fn id_of(&self, role: ButtonRole) -> Option<u32> {
        self.buttons
            .iter()
            .find(|(_, b)| b.role == role)
            .map(|(_, b)| b.id)
    }

    /// The dialog closing with `button`: the field values (none on Cancel)
    /// plus what the logic adds, unless the logic keeps it open.
    fn close(&mut self, ui: &mut Ui, button: Option<u32>) -> Option<DialogOut> {
        let cancel = button.is_some() && button == self.id_of(ButtonRole::Cancel);
        let mut values = if cancel { Vec::new() } else { ui.form_values() };
        if let (Some(b), false, Some(l)) = (button, cancel, self.logic.as_mut()) {
            match l.finish(ui, b) {
                Finish::Stay => return None,
                Finish::Close(more) => values.extend(more),
            }
        }
        Some(DialogOut::Close(DialogResult { button, values }))
    }

    /// Translate one event of the dialog's Ui (`ui`: to read the fields and
    /// for the logic to change).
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
                let p = self.id_of(ButtonRole::Primary);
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

