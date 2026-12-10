use rot_ui::{
    Align, ButtonRole, Checkbox, ComboBox, Container, DateEdit, DialogBody, DialogButton,
    DialogSpec, DialogWidth, Id, Layout, Space, SpinBox, TextInput, Ui, WidgetId, form_field,
};

use rot_core::locale::CivilDate;

use crate::config::Config;

pub const CANCEL: u32 = 0;
pub const OK: u32 = 1;

pub const LABEL: &str = "label";
pub const USERNAME: &str = "username";
pub const URL: &str = "url";
pub const SECRET: &str = "secret";
pub const CONFIRM: &str = "confirm";
pub const GENERATE: &str = "generate";
pub const KEYRING: &str = "keyring";
pub const VALUE: &str = "value";
pub const NAME: &str = "name";
pub const COMMENT: &str = "comment";
pub const KIND: &str = "kind";
pub const BITS: &str = "bits";
pub const AGENT: &str = "agent";
pub const EMAIL: &str = "email";
pub const EXPIRES: &str = "expires";
pub const NEVER: &str = "never";

pub const SSH_KINDS: [&str; 3] = ["ed25519", "rsa", "ecdsa"];
pub const GPG_ALGORITHMS: [(&str, &str); 4] = [
    ("ed25519", "Ed25519 and Cv25519"),
    ("rsa4096", "RSA 4096"),
    ("rsa3072", "RSA 3072"),
    ("default", "GnuPG default"),
];

pub fn form(ui: &mut Ui, body: impl Into<WidgetId>) -> Id<Container> {
    ui.add(body, Container::new(), Layout::column().gap(Space::Sm))
}

fn text_row(
    ui: &mut Ui,
    form: Id<Container>,
    name: &str,
    text: &str,
    input: TextInput,
) -> WidgetId {
    let control = form_field(ui, form, text);
    let id = ui.add(control, input, Layout::default().grow(1.0));
    ui.set_name(id, name);
    id.id()
}

fn buttons(spec: DialogSpec, ok: &str) -> DialogSpec {
    spec.button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, ok, ButtonRole::Primary))
}

pub fn new_item(
    keyrings: Vec<String>,
    selected: usize,
    fields: bool,
    generator: bool,
) -> DialogSpec {
    let spec = DialogSpec::new(
        "New item",
        DialogBody::Custom(Box::new(move |ui, body| {
            let g = form(ui, body);
            if keyrings.len() > 1 {
                let control = form_field(ui, g, "Keyring");
                let c = ui.add(
                    control,
                    ComboBox::new(keyrings, Some(selected)),
                    Layout::default().grow(1.0),
                );
                ui.set_name(c, KEYRING);
            }
            let first = text_row(ui, g, LABEL, "Label", TextInput::new());
            if fields {
                text_row(ui, g, USERNAME, "Username", TextInput::new());
                text_row(ui, g, URL, "Address", TextInput::new());
            }
            text_row(ui, g, SECRET, "Secret", TextInput::password());
            let control = form_field(ui, g, "");
            let c = ui.add(
                control,
                Checkbox::new("Generate a password", generator),
                Layout::default(),
            );
            ui.set_name(c, GENERATE);
            ui.set_focus(Some(first));
        })),
    );
    buttons(spec, "Create")
}

pub fn prompt(title: &str, text: &str, value: &str, ok: &str) -> DialogSpec {
    let spec = DialogSpec::new(title, DialogBody::Text(text.to_string()))
        .width(DialogWidth::Narrow)
        .text_field_selected(VALUE, "Name", value, 0..value.len());
    buttons(spec, ok)
}

pub fn passphrase(title: &str, text: &str, confirm: bool, ok: &str) -> DialogSpec {
    let mut spec = DialogSpec::new(title, DialogBody::Text(text.to_string()))
        .width(DialogWidth::Narrow)
        .password_field(SECRET, "Passphrase");
    if confirm {
        spec = spec.password_field(CONFIRM, "Repeat the passphrase");
    }
    buttons(spec, ok)
}

pub fn ssh_generate(cfg: &Config, comment: &str) -> DialogSpec {
    let kind = SSH_KINDS
        .iter()
        .position(|k| *k == cfg.ssh.kind)
        .unwrap_or(0);
    let default_name = format!("id_{}", SSH_KINDS.get(kind).copied().unwrap_or("ed25519"));
    let bits = f64::from(cfg.ssh.rsa_bits);
    let agent = cfg.ssh.agent_on_generate;
    let comment = comment.to_string();
    let spec = DialogSpec::new(
        "Generate an SSH key",
        DialogBody::Custom(Box::new(move |ui, body| {
            let g = form(ui, body);
            let first = text_row(
                ui,
                g,
                NAME,
                "File name",
                TextInput::new().with_value(default_name),
            );
            let control = form_field(ui, g, "Type");
            let k = ui.add(
                control,
                ComboBox::new(["Ed25519", "RSA", "ECDSA"], Some(kind)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(k, KIND);
            let control = form_field(ui, g, "Size (RSA, ECDSA)");
            let b = ui.add(
                control,
                SpinBox::new(256.0, 16384.0, bits)
                    .step(256.0)
                    .suffix(" bits"),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(b, BITS);
            text_row(
                ui,
                g,
                COMMENT,
                "Comment",
                TextInput::new().with_value(comment),
            );
            text_row(ui, g, SECRET, "Passphrase", TextInput::password());
            text_row(
                ui,
                g,
                CONFIRM,
                "Repeat the passphrase",
                TextInput::password(),
            );
            let control = form_field(ui, g, "");
            let a = ui.add(
                control,
                Checkbox::new("Add the key to the agent", agent),
                Layout::default(),
            );
            ui.set_name(a, AGENT);
            ui.set_focus(Some(first));
        })),
    )
    .width(DialogWidth::Wide);
    buttons(spec, "Generate")
}

pub fn gpg_generate(cfg: &Config) -> DialogSpec {
    let algorithm = GPG_ALGORITHMS
        .iter()
        .position(|(id, _)| *id == cfg.gpg.algorithm)
        .unwrap_or(0);
    let months = i32::try_from(cfg.gpg.expires_months).unwrap_or(i32::MAX);
    let spec = DialogSpec::new(
        "Generate an OpenPGP key",
        DialogBody::Custom(Box::new(move |ui, body| {
            let g = form(ui, body);
            let first = text_row(ui, g, NAME, "Full name", TextInput::new());
            text_row(ui, g, EMAIL, "Email", TextInput::new());
            text_row(ui, g, COMMENT, "Comment", TextInput::new());
            let control = form_field(ui, g, "Type");
            let k = ui.add(
                control,
                ComboBox::new(GPG_ALGORITHMS.iter().map(|(_, l)| *l), Some(algorithm)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(k, KIND);
            let control = form_field(ui, g, "Expires");
            let line = ui.add(control, Container::new(), Layout::row().gap(Space::Sm));
            let date = ui.add(
                line,
                DateEdit::new(CivilDate::today().add_months(months.max(1))),
                Layout::default(),
            );
            ui.set_name(date, EXPIRES);
            let never = ui.add(
                line,
                Checkbox::new("Never expires", months == 0),
                Layout::default(),
            );
            ui.set_name(never, NEVER);
            text_row(ui, g, SECRET, "Passphrase", TextInput::password());
            text_row(
                ui,
                g,
                CONFIRM,
                "Repeat the passphrase",
                TextInput::password(),
            );
            ui.set_focus(Some(first));
        })),
    )
    .width(DialogWidth::Wide);
    buttons(spec, "Generate")
}
