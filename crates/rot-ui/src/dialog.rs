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
    #[cfg(test)]
    pub(crate) fn button_id(&self, id: u32) -> Option<Id<Button>> {
        self.buttons
            .iter()
            .find(|(_, b)| b.id == id)
            .map(|(w, _)| *w)
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::{KeyPress, Mods};
    use crate::{TextInput, theme};

    fn dialog(spec: DialogSpec) -> (Ui, DialogState) {
        let mut ui = Ui::new(&theme::builtin_tokens());
        let st = DialogState::build(spec, &mut ui);
        ui.resize(spec_width(), 300.0, 1.0);
        (ui, st)
    }

    /// The next event that is not a focus change.
    fn next(ui: &mut Ui) -> Event {
        loop {
            match ui.next_event().expect("an event") {
                Event::FocusLost(_) => {}
                e => return e,
            }
        }
    }

    #[test]
    fn form_fields_come_back_in_the_result_but_not_on_cancel() {
        let spec = DialogSpec::new("Rename", DialogBody::Text("New name".into()))
            .text_field_selected("name", "Name", "photo.jpg", 0..5)
            .check_field("all", "Apply to all", true)
            .button(DialogButton::new(0, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(1, "Rename", ButtonRole::Primary));
        let (mut ui, mut st) = dialog(spec);
        let f = ui.focused().unwrap();
        assert_eq!(ui.named("name"), Some(f), "the first field has the focus");
        ui.key(KeyPress::text("x"));
        let _changed = next(&mut ui);
        ui.key(KeyPress::new(Key::Enter));
        let e = next(&mut ui);
        let Some(DialogOut::Close(mut r)) = st.event(&mut ui, e) else {
            panic!("closes")
        };
        assert!(r.is(1));
        assert_eq!(r.text("name"), Some("x.jpg"));
        assert_eq!(r.bool("all"), Some(true));
        assert_eq!(r.take_text("name").as_deref(), Some("x.jpg"));
        let Some(DialogOut::Close(r)) = st.event(&mut ui, Event::Cancel) else {
            panic!("closes")
        };
        assert!(r.is(0) && r.values.is_empty());
    }

    fn spec_width() -> f32 {
        theme::Metrics::from_tokens(&theme::builtin_tokens()).dialog_narrow
    }

    fn three() -> DialogSpec {
        DialogSpec::new("Rename", DialogBody::Text("Name the file".into()))
            .button(DialogButton::new(2, "Apply", ButtonRole::Primary))
            .button(DialogButton::new(3, "Reset", ButtonRole::Secondary))
            .button(DialogButton::new(1, "Cancel", ButtonRole::Cancel))
    }

    #[test]
    fn button_row_puts_secondary_left_and_primary_right() {
        let (mut ui, st) = dialog(three());
        ui.layout();
        let x: Vec<f32> = st
            .buttons
            .iter()
            .map(|(id, _)| ui.bounds(*id).unwrap().x0)
            .collect();
        let roles: Vec<ButtonRole> = st.buttons.iter().map(|(_, b)| b.role).collect();
        assert_eq!(
            roles,
            [
                ButtonRole::Secondary,
                ButtonRole::Cancel,
                ButtonRole::Primary
            ]
        );
        assert!(x[0] < x[1] && x[1] < x[2], "{x:?}");
        // The primary button is flush right (inside the padding).
        let last = ui.bounds(st.buttons[2].0).unwrap();
        assert!((last.x1 - (spec_width() - ui.theme().metrics.lg)).abs() < 0.5);
        // The primary button has the focus.
        assert_eq!(ui.focused(), Some(st.buttons[2].0.id()));
    }

    #[test]
    fn enter_is_primary_escape_is_cancel() {
        let (mut ui, mut st) = dialog(three());
        // Focus the Reset button: Enter then clicks that button itself.
        ui.set_focus(Some(st.buttons[0].0.id()));
        ui.key(KeyPress::new(Key::Enter));
        let e = next(&mut ui);
        assert_eq!(
            st.event(&mut ui, e),
            Some(DialogOut::Close(DialogResult::new(Some(3))))
        );
        // Nothing focused: Enter falls through to the primary action.
        ui.set_focus(None);
        ui.key(KeyPress::new(Key::Enter));
        let e = next(&mut ui);
        assert_eq!(
            st.event(&mut ui, e),
            Some(DialogOut::Close(DialogResult::new(Some(2))))
        );
        ui.key(KeyPress::new(Key::Escape));
        let e = next(&mut ui);
        assert_eq!(
            st.event(&mut ui, e),
            Some(DialogOut::Close(DialogResult::new(Some(1))))
        );
        assert_eq!(
            st.event(&mut ui, Event::CloseRequested),
            Some(DialogOut::Close(DialogResult::new(Some(1))))
        );
        // Modifiers keep Enter for the app.
        let k = KeyPress::new(Key::Enter).with_mods(Mods {
            ctrl: true,
            ..Mods::default()
        });
        assert_eq!(st.event(&mut ui, Event::Key(k)), None);
    }

    #[test]
    fn without_a_cancel_button_escape_closes_with_none() {
        let spec = DialogSpec::new("Done", DialogBody::Text("Finished".into()))
            .button(DialogButton::new(7, "Close", ButtonRole::Primary));
        let (mut ui, mut st) = dialog(spec);
        assert_eq!(
            st.event(&mut ui, Event::Cancel),
            Some(DialogOut::Close(DialogResult::new(None)))
        );
    }

    #[test]
    fn custom_body_events_are_forwarded_and_submit_is_primary() {
        let body: BodyBuilder = Box::new(|ui, body| {
            let id = ui.add(body, TextInput::new(), Layout::default());
            ui.set_focus(Some(id.id()));
        });
        let spec = DialogSpec::new("New", DialogBody::Custom(body))
            .button(DialogButton::new(1, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(2, "Create", ButtonRole::Primary));
        let (mut ui, mut st) = dialog(spec);
        let f = ui.focused().unwrap();
        assert!(!st.buttons.iter().any(|(id, _)| id.id() == f));
        ui.key(KeyPress::text("a"));
        let e = next(&mut ui);
        assert_eq!(e, Event::Changed(f));
        assert_eq!(st.event(&mut ui, e.clone()), Some(DialogOut::Forward(e)));
        ui.key(KeyPress::new(Key::Enter));
        let e = next(&mut ui);
        assert_eq!(e, Event::Submitted(f));
        assert_eq!(
            st.event(&mut ui, e),
            Some(DialogOut::Close(DialogResult::new(Some(2))))
        );
    }

    #[test]
    fn dialog_updates_are_requests_applied_to_the_dialogs_own_ui() {
        let mut app = Ui::new(&theme::builtin_tokens());
        let slot = std::rc::Rc::new(std::cell::Cell::new(None));
        let s = slot.clone();
        let body: BodyBuilder = Box::new(move |ui, body| {
            s.set(Some(ui.add(
                body,
                Label::new("Calculating"),
                Layout::default(),
            )));
        });
        let d = app.open_dialog(DialogSpec::new("P", DialogBody::Custom(body)));
        let other = app.open_dialog(DialogSpec::new("Q", DialogBody::Text("x".into())));
        let label = slot.clone();
        app.update_dialog(d, move |ui| {
            let id = label.get().unwrap();
            ui.get_mut(id).unwrap().set_text("42 bytes");
        });
        let mut reqs = app.take_surface_requests();
        assert_eq!(reqs.len(), 3, "open, open, update: in order");
        let Some(crate::SurfaceRequest::UpdateDialog { id, update }) = reqs.pop() else {
            panic!("an update request");
        };
        assert_eq!(id, d);
        assert_ne!(id, other);
        // The platform builds the dialog's Ui from the open request, then
        // runs the update on it.
        let Some(crate::SurfaceRequest::OpenDialog { spec, .. }) = reqs.into_iter().next() else {
            panic!("the open request");
        };
        let mut dui = app.new_like();
        let _st = DialogState::build(*spec, &mut dui);
        dui.resize(420.0, 300.0, 1.0);
        let id = slot.get().unwrap();
        assert_eq!(dui.get(id).unwrap().text(), "Calculating");
        update(&mut dui);
        assert_eq!(dui.get(id).unwrap().text(), "42 bytes");
    }

    #[test]
    fn message_dialog_names_what_changes() {
        let spec = MessageDialog::confirm(
            "Delete files",
            "These files will be deleted:",
            "Delete 2 files",
        )
        .change("/home/me/a.iso")
        .change("/home/me/b.iso")
        .spec();
        assert_eq!(spec.buttons.len(), 2);
        let primary = spec
            .buttons
            .iter()
            .find(|b| b.role == ButtonRole::Primary)
            .unwrap();
        assert_eq!(primary.label, "Delete 2 files");
        assert_eq!(primary.id, MESSAGE_CONFIRM);
        let (mut ui, _st) = dialog(spec);
        // Summary + two change lines + button row under the root.
        let labels = ui
            .access_tree()
            .into_iter()
            .filter(|n| n.access.role == crate::Role::Label)
            .count();
        assert_eq!(labels, 3);
    }

    #[test]
    fn dialog_widths_follow_the_tokens() {
        use rot_theme::Density;
        let spec = |w| DialogSpec::new("t", DialogBody::Text("x".into())).width(w);
        for d in [Density::Compact, Density::Normal, Density::Comfortable] {
            let mut t = theme::builtin_tokens();
            t.spacing = d.spacing();
            let m = theme::Metrics::from_tokens(&t);
            assert_eq!(spec(DialogWidth::Narrow).width_in(&m), m.dialog_narrow);
            assert_eq!(spec(DialogWidth::Normal).width_in(&m), m.dialog_normal);
            assert_eq!(spec(DialogWidth::Wide).width_in(&m), m.dialog_wide);
            let default = DialogSpec::new("t", DialogBody::Text("x".into()));
            assert_eq!(default.width_in(&m), m.dialog_normal);
            assert!(m.dialog_narrow < m.dialog_normal && m.dialog_normal < m.dialog_wide);
        }
    }
}
