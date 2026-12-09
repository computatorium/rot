//! The Wi-Fi password dialog. The text goes from the field into a shared
//! buffer that the app takes when the dialog closes; from there it goes to
//! NetworkManager in one call and is overwritten. It is never logged,
//! stored or put into a model type.
//!
//! ROT-GAP(ui-password-input): rot-ui's TextInput has no masked mode and a
//! dialog's widgets cannot be read by the app, so the field below wraps a
//! TextInput and mirrors its text into the shared buffer; the password is
//! shown while it is typed.

use std::sync::{Arc, Mutex};

use rot_ui::{
    Access, ButtonRole, CursorShape, Cx, DialogBody, DialogButton, DialogSpec, ImeState, Input,
    KeyPress, Label, Layout, PaintCx, TextInput, Widget,
};

pub const CONNECT: u32 = 1;
pub const CANCEL: u32 = 0;

/// What the dialog collects; the app keeps the other end.
pub type Shared = Arc<Mutex<String>>;

/// A text field that copies what is typed into `shared`.
pub struct SecretField {
    inner: TextInput,
    shared: Shared,
}

impl SecretField {
    pub fn new(shared: Shared) -> SecretField {
        SecretField {
            inner: TextInput::new().placeholder("Password"),
            shared,
        }
    }

    fn mirror(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.clear();
            s.push_str(self.inner.text());
        }
    }
}

impl Widget for SecretField {
    fn measure(&mut self, cx: &mut Cx<'_>, max_w: Option<f32>) -> (f32, f32) {
        self.inner.measure(cx, max_w)
    }
    fn paint(&mut self, cx: &mut PaintCx<'_, '_>) {
        self.inner.paint(cx);
    }
    fn input(&mut self, cx: &mut Cx<'_>, ev: &Input) -> bool {
        let used = self.inner.input(cx, ev);
        self.mirror();
        used
    }
    fn global_key(&mut self, cx: &mut Cx<'_>, k: &KeyPress) -> bool {
        self.inner.global_key(cx, k)
    }
    fn focusable(&self) -> bool {
        self.inner.focusable()
    }
    fn cursor(&self) -> CursorShape {
        self.inner.cursor()
    }
    fn invalidate(&mut self) {
        self.inner.invalidate();
    }
    fn access(&self) -> Access {
        self.inner.access()
    }
    fn ime(&self) -> Option<ImeState> {
        self.inner.ime()
    }
}

pub fn dialog(ssid: &str, shared: Shared) -> DialogSpec {
    let text = format!(
        "Enter the password for {ssid}. It goes to NetworkManager only; Settings does not keep it."
    );
    DialogSpec::new(
        "Connect to Wi-Fi",
        DialogBody::Custom(Box::new(move |ui, body| {
            ui.add(body, Label::new(text).wrap(), Layout::default());
            let f = ui.add(body, SecretField::new(shared), Layout::default());
            ui.set_focus(Some(f.id()));
        })),
    )
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(CONNECT, "Connect", ButtonRole::Primary))
}
