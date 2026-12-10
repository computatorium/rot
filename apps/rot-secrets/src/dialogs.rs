use rot_ui::{
    Align, ButtonRole, Checkbox, ComboBox, Container, DialogBody, DialogButton, DialogSpec,
    DialogWidth, Id, Label, Layout, Space, SpinBox, TextInput, Ui, WidgetId,
};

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

pub const SSH_KINDS: [&str; 3] = ["ed25519", "rsa", "ecdsa"];
pub const GPG_ALGORITHMS: [(&str, &str); 4] = [
    ("ed25519", "Ed25519 and Cv25519"),
    ("rsa4096", "RSA 4096"),
    ("rsa3072", "RSA 3072"),
    ("default", "GnuPG default"),
];

pub fn grid(ui: &mut Ui, body: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        body,
        Container::new(),
        Layout::grid(2).gap(Space::Sm).align(Align::Center),
    )
}

pub fn caption(ui: &mut Ui, grid: Id<Container>, text: &str) {
    let w = ui.theme().metrics.form_label_w;
    ui.add(grid, Label::new(text), Layout::default().width(w));
}

fn text_row(
    ui: &mut Ui,
    grid: Id<Container>,
    name: &str,
    text: &str,
    input: TextInput,
) -> WidgetId {
    caption(ui, grid, text);
    let id = ui.add(grid, input, Layout::default().grow(1.0));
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
            let g = grid(ui, body);
            if keyrings.len() > 1 {
                caption(ui, g, "Keyring");
                let c = ui.add(
                    g,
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
            ui.add(g, Label::new(""), Layout::default());
            let c = ui.add(
                g,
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
            let g = grid(ui, body);
            let first = text_row(
                ui,
                g,
                NAME,
                "File name",
                TextInput::new().with_value(default_name),
            );
            caption(ui, g, "Type");
            let k = ui.add(
                g,
                ComboBox::new(["Ed25519", "RSA", "ECDSA"], Some(kind)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(k, KIND);
            caption(ui, g, "Size (RSA, ECDSA)");
            let b = ui.add(
                g,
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
            ui.add(g, Label::new(""), Layout::default());
            let a = ui.add(
                g,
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
    let expires = cfg.gpg.expires.clone();
    let spec = DialogSpec::new(
        "Generate an OpenPGP key",
        DialogBody::Custom(Box::new(move |ui, body| {
            let g = grid(ui, body);
            let first = text_row(ui, g, NAME, "Full name", TextInput::new());
            text_row(ui, g, EMAIL, "Email", TextInput::new());
            text_row(ui, g, COMMENT, "Comment", TextInput::new());
            caption(ui, g, "Type");
            let k = ui.add(
                g,
                ComboBox::new(GPG_ALGORITHMS.iter().map(|(_, l)| *l), Some(algorithm)),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(k, KIND);
            text_row(
                ui,
                g,
                EXPIRES,
                "Expires",
                TextInput::new().with_value(expires),
            );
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
