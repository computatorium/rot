//! The dialogs Settings opens, as rot-ui form dialogs: the values come back
//! in the [`rot_ui::DialogResult`] (text values are wiped when it is dropped,
//! so a Wi-Fi password lives only as long as the one call that hands it to
//! NetworkManager).

use rot_ui::{ButtonRole, DialogBody, DialogButton, DialogSpec};

pub const CONNECT: u32 = 1;
pub const CANCEL: u32 = 0;

/// Result key of the Wi-Fi password.
pub const PASSWORD: &str = "password";
/// Result key of a Bluetooth PIN or passkey.
pub const CODE: &str = "code";

fn with_buttons(spec: DialogSpec, action: &str) -> DialogSpec {
    spec.button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(CONNECT, action, ButtonRole::Primary))
}

/// The Wi-Fi password: a masked field, value [`PASSWORD`].
pub fn wifi(ssid: &str) -> DialogSpec {
    let text = format!(
        "Enter the password for {ssid}. It goes to NetworkManager only; Settings does not keep it."
    );
    with_buttons(
        DialogSpec::new("Connect to Wi-Fi", DialogBody::Text(text))
            .password_field(PASSWORD, "Password"),
        "Connect",
    )
}

/// A short code (Bluetooth PIN or passkey; visible, it is typed on the other
/// device too): value [`CODE`].
pub fn code(title: &str, text: String, label: &str) -> DialogSpec {
    with_buttons(
        DialogSpec::new(title, DialogBody::Text(text)).text_field(CODE, label, ""),
        "Pair",
    )
}

/// Visible text fields `(key, label)`; the first has the focus. Result ids:
/// [`CANCEL`] and [`CONNECT`].
pub fn form(title: &str, text: String, fields: &[(&str, &str)], action: &str) -> DialogSpec {
    let mut spec = DialogSpec::new(title, DialogBody::Text(text));
    for (key, label) in fields {
        spec = spec.text_field(*key, *label, "");
    }
    with_buttons(spec, action)
}
