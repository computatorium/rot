use rot_ui::{
    Align, Button, ButtonRole, Checkbox, ComboBox, Container, DialogBody, DialogButton,
    DialogLogic, DialogSpec, DialogWidth, Event, Finish, Id, Label, Layout, LogicOut, Space,
    SpinBox, TextInput, Ui, WidgetId,
};

use crate::config::{Config, Generator};
use crate::generate::{self, Spec};

pub const CANCEL: u32 = 0;
pub const OK: u32 = 1;
pub const REGENERATE: u32 = 2;
pub const COPY: u32 = 3;

pub const LABEL: &str = "label";
pub const USERNAME: &str = "username";
pub const URL: &str = "url";
pub const SECRET: &str = "secret";
pub const CONFIRM: &str = "confirm";
pub const GENERATE: &str = "generate";
pub const KEYRING: &str = "keyring";
pub const VALUE: &str = "value";
pub const PASSWORD: &str = "password";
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

fn grid(ui: &mut Ui, body: WidgetId) -> Id<Container> {
    ui.add(
        body,
        Container::new(),
        Layout::grid(2).gap(Space::Sm).align(Align::Center),
    )
}

fn caption(ui: &mut Ui, grid: Id<Container>, text: &str) {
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

struct Generating {
    spec: Spec,
    output: Option<Id<TextInput>>,
    note: Option<Id<Label>>,
    length: Option<Id<SpinBox>>,
    words: Option<Id<SpinBox>>,
    flags: Vec<(Id<Checkbox>, usize)>,
    separator: Option<Id<TextInput>>,
}

const FLAG_LOWER: usize = 0;
const FLAG_UPPER: usize = 1;
const FLAG_DIGITS: usize = 2;
const FLAG_SYMBOLS: usize = 3;
const FLAG_AMBIGUOUS: usize = 4;
const FLAG_PASSPHRASE: usize = 5;

impl Generating {
    fn read(&mut self, ui: &Ui) {
        if let Some(n) = self.length.and_then(|i| ui.get(i)).map(SpinBox::value) {
            self.spec.length = n as usize;
        }
        if let Some(n) = self.words.and_then(|i| ui.get(i)).map(SpinBox::value) {
            self.spec.words = n as usize;
        }
        if let Some(s) = self.separator.and_then(|i| ui.get(i)) {
            self.spec.separator = s.value().to_string();
        }
        for (id, flag) in &self.flags {
            let on = ui.get(*id).is_some_and(Checkbox::value);
            match *flag {
                FLAG_LOWER => self.spec.lower = on,
                FLAG_UPPER => self.spec.upper = on,
                FLAG_DIGITS => self.spec.digits = on,
                FLAG_SYMBOLS => self.spec.symbols = on,
                FLAG_AMBIGUOUS => self.spec.exclude_ambiguous = on,
                _ => self.spec.passphrase = on,
            }
        }
    }

    fn regenerate(&mut self, ui: &mut Ui) {
        self.read(ui);
        let (text, note) = match generate::generate(&self.spec) {
            Ok(s) => (s.expose().to_string(), generate::strength(&self.spec)),
            Err(e) => (String::new(), e),
        };
        if let Some(o) = self.output {
            ui.update(o, |t| t.set_value(text));
        }
        if let Some(n) = self.note {
            ui.update(n, |l| l.set_text(note));
        }
    }

    fn owns(&self, w: WidgetId) -> bool {
        self.length.is_some_and(|i| i.id() == w)
            || self.words.is_some_and(|i| i.id() == w)
            || self.separator.is_some_and(|i| i.id() == w)
            || self.flags.iter().any(|(i, _)| i.id() == w)
    }
}

impl DialogLogic for Generating {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let g = grid(ui, body);
        caption(ui, g, "Password");
        let out = ui.add(g, TextInput::new(), Layout::default().grow(1.0));
        ui.set_name(out, PASSWORD);
        self.output = Some(out);
        ui.add(g, Label::new(""), Layout::default());
        self.note = Some(ui.add(
            g,
            Label::new("").tone(rot_ui::Tone::Muted),
            Layout::default(),
        ));
        caption(ui, g, "Length");
        self.length = Some(ui.add(
            g,
            SpinBox::new(4.0, 256.0, self.spec.length as f64).step(1.0),
            Layout::default().align_self(Align::Start),
        ));
        let flags = [
            ("Lowercase letters", self.spec.lower, FLAG_LOWER),
            ("Uppercase letters", self.spec.upper, FLAG_UPPER),
            ("Digits", self.spec.digits, FLAG_DIGITS),
            ("Symbols", self.spec.symbols, FLAG_SYMBOLS),
            (
                "Avoid look-alike characters",
                self.spec.exclude_ambiguous,
                FLAG_AMBIGUOUS,
            ),
            ("Use words instead", self.spec.passphrase, FLAG_PASSPHRASE),
        ];
        for (label, on, flag) in flags {
            ui.add(g, Label::new(""), Layout::default());
            let c = ui.add(g, Checkbox::new(label, on), Layout::default());
            self.flags.push((c, flag));
        }
        caption(ui, g, "Words");
        self.words = Some(ui.add(
            g,
            SpinBox::new(2.0, 32.0, self.spec.words as f64).step(1.0),
            Layout::default().align_self(Align::Start),
        ));
        caption(ui, g, "Separator");
        self.separator = Some(ui.add(
            g,
            TextInput::new().with_value(self.spec.separator.clone()),
            Layout::default().align_self(Align::Start),
        ));
        self.regenerate(ui);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::Toggled(w, _) | Event::Changed(w) if self.owns(*w) => {
                self.regenerate(ui);
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button == REGENERATE {
            self.regenerate(ui);
            return Finish::Stay;
        }
        Finish::Close(Vec::new())
    }
}

pub fn generator(g: &Generator, accept: &str) -> DialogSpec {
    let logic = Generating {
        spec: Spec::from_config(g),
        output: None,
        note: None,
        length: None,
        words: None,
        flags: Vec::new(),
        separator: None,
    };
    let mut spec = DialogSpec::with_logic("Password generator", Box::new(logic))
        .width(DialogWidth::Normal)
        .button(DialogButton::new(CANCEL, "Close", ButtonRole::Cancel))
        .button(DialogButton::new(
            REGENERATE,
            "Generate again",
            ButtonRole::Secondary,
        ));
    if accept != "Copy" {
        spec = spec.button(DialogButton::new(COPY, "Copy", ButtonRole::Secondary));
    }
    spec.button(DialogButton::new(OK, accept, ButtonRole::Primary))
}
