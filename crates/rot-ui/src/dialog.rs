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
//! Cancel. The app opens a dialog with [`Ui::open_dialog`] and gets
//! [`Event::DialogClosed`]; events of widgets in a custom body arrive as
//! [`Event::Dialog`].

use crate::layout::{Align, Layout, Space};
use crate::ui::Ui;
use crate::widget::{Container, Event, Id, Key, WidgetId};
use crate::widgets::{Button, Label};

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

// ROT-GAP(ui-dialogs): dialogs have a fixed size (the height is taken from
// the body when it opens) and no portal-backed pickers.
/// Fills the body container of a dialog.
pub type BodyBuilder = Box<dyn FnOnce(&mut Ui, WidgetId)>;

pub enum DialogBody {
    /// Wrapped plain text.
    Text(String),
    /// App-built widgets under the given container; focus set here wins
    /// over the default (the primary button).
    Custom(BodyBuilder),
}

pub struct DialogSpec {
    pub title: String,
    pub body: DialogBody,
    pub buttons: Vec<DialogButton>,
    /// Logical width; the height follows the content.
    pub width: f32,
    /// Block the parent while open (xdg-dialog modal hint + input gate).
    pub modal: bool,
}

impl DialogSpec {
    pub fn new(title: impl Into<String>, body: DialogBody) -> DialogSpec {
        DialogSpec {
            title: title.into(),
            body,
            buttons: Vec::new(),
            width: 420.0,
            modal: true,
        }
    }
    pub fn button(mut self, b: DialogButton) -> DialogSpec {
        self.buttons.push(b);
        self
    }
    pub fn width(mut self, w: f32) -> DialogSpec {
        self.width = w;
        self
    }
    pub fn modeless(mut self) -> DialogSpec {
        self.modal = false;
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
            ui.add(body, Label::new(summary).wrap(), Layout::default());
            for c in changes {
                ui.add(
                    body,
                    Label::new(format!("\u{2022} {c}")).wrap(),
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
    /// Close the dialog; the button that ended it, if any.
    Close(Option<u32>),
    /// Pass an event of the custom body on to the app.
    Forward(Event),
}

/// Behaviour of one open dialog's Ui.
pub struct DialogState {
    buttons: Vec<(Id<Button>, DialogButton)>,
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
        match spec.body {
            DialogBody::Text(t) => {
                ui.add(body, Label::new(t).wrap(), Layout::default());
            }
            DialogBody::Custom(f) => f(ui, body.id()),
        }
        DialogState { buttons }
    }

    fn id_of(&self, role: ButtonRole) -> Option<u32> {
        self.buttons
            .iter()
            .find(|(_, b)| b.role == role)
            .map(|(_, b)| b.id)
    }

    /// Translate one event of the dialog's Ui.
    pub fn event(&self, e: Event) -> Option<DialogOut> {
        match e {
            Event::Clicked(w) => match self.buttons.iter().find(|(id, _)| w == *id) {
                Some((_, b)) => Some(DialogOut::Close(Some(b.id))),
                None => Some(DialogOut::Forward(Event::Clicked(w))),
            },
            Event::Cancel | Event::CloseRequested => {
                Some(DialogOut::Close(self.id_of(ButtonRole::Cancel)))
            }
            Event::Key(k) if k.key == Key::Enter && k.mods == Default::default() => self
                .id_of(ButtonRole::Primary)
                .map(|id| DialogOut::Close(Some(id))),
            Event::Submitted(_) => self
                .id_of(ButtonRole::Primary)
                .map(|id| DialogOut::Close(Some(id))),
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

    fn spec_width() -> f32 {
        420.0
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
        assert!((last.x1 - (420.0 - ui.theme().metrics.lg)).abs() < 0.5);
        // The primary button has the focus.
        assert_eq!(ui.focused(), Some(st.buttons[2].0.id()));
    }

    #[test]
    fn enter_is_primary_escape_is_cancel() {
        let (mut ui, st) = dialog(three());
        // Focus the Reset button: Enter then clicks that button itself.
        ui.set_focus(Some(st.buttons[0].0.id()));
        ui.key(KeyPress::new(Key::Enter));
        let e = ui.next_event().unwrap();
        assert_eq!(st.event(e), Some(DialogOut::Close(Some(3))));
        // Nothing focused: Enter falls through to the primary action.
        ui.set_focus(None);
        ui.key(KeyPress::new(Key::Enter));
        let e = ui.next_event().unwrap();
        assert_eq!(st.event(e), Some(DialogOut::Close(Some(2))));
        ui.key(KeyPress::new(Key::Escape));
        let e = ui.next_event().unwrap();
        assert_eq!(st.event(e), Some(DialogOut::Close(Some(1))));
        assert_eq!(
            st.event(Event::CloseRequested),
            Some(DialogOut::Close(Some(1)))
        );
        // Modifiers keep Enter for the app.
        let k = KeyPress::new(Key::Enter).with_mods(Mods {
            ctrl: true,
            ..Mods::default()
        });
        assert_eq!(st.event(Event::Key(k)), None);
    }

    #[test]
    fn without_a_cancel_button_escape_closes_with_none() {
        let spec = DialogSpec::new("Done", DialogBody::Text("Finished".into()))
            .button(DialogButton::new(7, "Close", ButtonRole::Primary));
        let (_ui, st) = dialog(spec);
        assert_eq!(st.event(Event::Cancel), Some(DialogOut::Close(None)));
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
        let (mut ui, st) = dialog(spec);
        let f = ui.focused().unwrap();
        assert!(!st.buttons.iter().any(|(id, _)| id.id() == f));
        ui.key(KeyPress::text("a"));
        let e = ui.next_event().unwrap();
        assert_eq!(e, Event::Changed(f));
        assert_eq!(st.event(e.clone()), Some(DialogOut::Forward(e)));
        ui.key(KeyPress::new(Key::Enter));
        let e = ui.next_event().unwrap();
        assert_eq!(e, Event::Submitted(f));
        assert_eq!(st.event(e), Some(DialogOut::Close(Some(2))));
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
        let mut dui = app.new_like(Default::default());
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
}
