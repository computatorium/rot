use rot_core::schema::Ty;
use rot_ui::{ButtonRole, DialogBody, DialogButton, DialogSpec};

pub const CONNECT: u32 = 1;
pub const CANCEL: u32 = 0;

pub const PASSWORD: &str = "password";

pub const ALL_USERS_KEY: &str = "all-users";

pub const CODE: &str = "code";

pub fn with_buttons(spec: DialogSpec, action: &str) -> DialogSpec {
    spec.button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(CONNECT, action, ButtonRole::Primary))
}

pub fn wifi(ssid: &str) -> DialogSpec {
    let text = format!(
        "Enter the password for {ssid}. It is kept in your Secrets vault and goes to NetworkManager; Settings does not keep it."
    );
    with_buttons(
        DialogSpec::new("Connect to Wi-Fi", DialogBody::Text(text))
            .password_field(PASSWORD, "Password")
            .check_field(ALL_USERS_KEY, crate::netforms::ALL_USERS, false),
        "Connect",
    )
}

pub fn code(title: &str, text: String, label: &str) -> DialogSpec {
    with_buttons(
        DialogSpec::new(title, DialogBody::Text(text)).text_field(CODE, label, ""),
        "Pair",
    )
}

pub fn picker(
    title: &str,
    text: String,
    field: (&str, &str),
    ty: Ty,
    value: &str,
    action: &str,
) -> DialogSpec {
    with_buttons(
        DialogSpec::new(title, DialogBody::Text(text)).pick_field(field.0, field.1, ty, value),
        action,
    )
}

pub fn form(title: &str, text: String, fields: &[(&str, &str)], action: &str) -> DialogSpec {
    let mut spec = DialogSpec::new(title, DialogBody::Text(text));
    for (key, label) in fields {
        spec = spec.text_field(*key, *label, "");
    }
    with_buttons(spec, action)
}
