use std::path::PathBuf;
use std::time::Duration;

use rot_kdbx::Cipher;
use rot_kdbx::yubikey::Slot;
use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, ButtonStyle, ComboBox, Container, DialogId, DialogResult, Event, FileDialog, Id,
    Label, Layout, LevelMeter, RadioGroup, Slider, Space, TextInput, Tone, Ui, Value, WidgetId,
};
use rot_vault::generate::{self, Preset};
use rot_vault::unlock::{Credentials, KdfKind, Security};

use super::vault_page::strength_view;
use super::worker::{NewKey, Tuning};
use crate::dialogs;

pub const PASSWORD: &str = "password";
pub const KEY_MODE: &str = "key_mode";
pub const KEY_FILE: &str = "key_file";
pub const HARDWARE: &str = "hardware";
pub const CIPHER: &str = "cipher";
pub const KDF: &str = "kdf";
pub const SECONDS: &str = "seconds";

const SUGGESTED: &str = "Memorable";
const NO_HARDWARE: &str = "No hardware key";
const CIPHERS: [(Cipher, &str); 3] = [
    (Cipher::ChaCha20, "ChaCha20"),
    (Cipher::Aes256, "AES-256"),
    (Cipher::Twofish, "Twofish"),
];
const SECONDS_MIN: f64 = 0.5;
const SECONDS_MAX: f64 = 5.0;
const SECONDS_STEP: f64 = 0.5;
pub const SECONDS_DEFAULT: f64 = 1.0;

pub fn caption(ui: &mut Ui, parent: impl Into<WidgetId>, text: &str) {
    ui.add(
        parent,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
}

pub fn column(ui: &mut Ui, body: impl Into<WidgetId>) -> Id<Container> {
    ui.add(
        body,
        Container::new(),
        Layout::column().gap(Space::Sm).align(Align::Stretch),
    )
}

pub fn path_text(path: &Option<PathBuf>, empty: &str) -> String {
    path.as_ref()
        .map_or_else(|| empty.to_string(), |p| p.display().to_string())
}

pub struct SecurityControls;

impl SecurityControls {
    pub fn add(ui: &mut Ui, parent: Id<Container>, security: Security) {
        let grid = dialogs::grid(ui, parent);
        dialogs::caption(ui, grid, "Cipher");
        let cipher = ui.add(
            grid,
            ComboBox::new(
                CIPHERS.iter().map(|(_, l)| *l),
                CIPHERS.iter().position(|(c, _)| *c == security.cipher),
            ),
            Layout::default().align_self(Align::Start),
        );
        ui.set_name(cipher, CIPHER);
        dialogs::caption(ui, grid, "Key derivation");
        let kdf = ui.add(
            grid,
            ComboBox::new(
                KdfKind::ALL.iter().map(|k| k.label()),
                KdfKind::ALL.iter().position(|k| *k == security.kdf),
            ),
            Layout::default().align_self(Align::Start),
        );
        ui.set_name(kdf, KDF);
        dialogs::caption(ui, grid, "Unlock time");
        let seconds = ui.add(
            grid,
            Slider::new(SECONDS_MIN, SECONDS_MAX, SECONDS_DEFAULT)
                .step(SECONDS_STEP)
                .decimals(1)
                .unit(" s"),
            Layout::default().grow(1.0),
        );
        ui.set_name(seconds, SECONDS);
    }

    pub fn tuning(r: &DialogResult, initial: Security) -> Option<Tuning> {
        let cipher = r
            .index(CIPHER)
            .and_then(|i| CIPHERS.get(i))
            .map_or(initial.cipher, |(c, _)| *c);
        let kdf = r
            .index(KDF)
            .and_then(|i| KdfKind::ALL.get(i))
            .copied()
            .unwrap_or(initial.kdf);
        let seconds = r.number(SECONDS).unwrap_or(SECONDS_DEFAULT);
        let security = Security { cipher, kdf };
        (security != initial || (seconds - SECONDS_DEFAULT).abs() > f64::EPSILON).then(|| Tuning {
            security,
            target: Duration::from_secs_f64(seconds),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    NewKey,
    OldKey,
}

pub struct KeyForm {
    presets: Vec<Preset>,
    slots: Vec<Slot>,
    password: Option<Id<TextInput>>,
    repeat: Option<Id<TextInput>>,
    meter: Option<Id<LevelMeter>>,
    suggest: Option<Id<Button>>,
    mode: Option<Id<RadioGroup>>,
    key_label: Option<Id<Label>>,
    hardware: Option<Id<ComboBox>>,
    key_file: Option<PathBuf>,
    picking: Option<(DialogId, Pick)>,
}

impl KeyForm {
    pub fn new(presets: Vec<Preset>, slots: Vec<Slot>) -> KeyForm {
        KeyForm {
            presets,
            slots,
            password: None,
            repeat: None,
            meter: None,
            suggest: None,
            mode: None,
            key_label: None,
            hardware: None,
            key_file: None,
            picking: None,
        }
    }

    pub fn first(&self) -> Option<WidgetId> {
        self.password.map(|p| p.id())
    }

    pub fn build(&mut self, ui: &mut Ui, col: Id<Container>) {
        caption(ui, col, "Master password");
        self.password = Some(ui.add(
            col,
            TextInput::password().placeholder("Master password"),
            Layout::default(),
        ));
        self.repeat = Some(ui.add(
            col,
            TextInput::password().placeholder("Repeat the password"),
            Layout::default(),
        ));
        self.meter = Some(
            ui.add(
                col,
                LevelMeter::new("Password strength")
                    .levels(2.0, 2.0)
                    .show_value(true),
                Layout::default(),
            ),
        );
        self.suggest = Some(ui.add(
            col,
            Button::new("Suggest a passphrase").style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        ));
        caption(ui, col, "Key file");
        self.mode = Some(ui.add(
            col,
            RadioGroup::new(
                [
                    "No key file",
                    "Create a new key file",
                    "Use an existing key file",
                ],
                0,
            ),
            Layout::default(),
        ));
        self.key_label = Some(ui.add(
            col,
            Label::new("").tone(Tone::Muted).wrap(true),
            Layout::default(),
        ));
        if !self.slots.is_empty() {
            caption(ui, col, "Hardware key");
            let items = std::iter::once(NO_HARDWARE.to_string()).chain(
                self.slots
                    .iter()
                    .map(|s| format!("YubiKey, slot {}", s.number())),
            );
            self.hardware = Some(ui.add(col, ComboBox::new(items, Some(0)), Layout::default()));
        }
        self.rate(ui);
    }

    fn picker(&mut self, ui: &mut Ui, what: Pick) {
        let spec = match what {
            Pick::NewKey => FileDialog::save("Vault.keyx")
                .title("Save the new key file")
                .filter("Key files", &["*.keyx", "*.key"]),
            Pick::OldKey => FileDialog::open()
                .title("Choose a key file")
                .filter("All files", &["*"]),
        };
        self.picking = Some((ui.open_file_dialog(spec), what));
    }

    fn show_key(&self, ui: &mut Ui) {
        if let Some(l) = self.key_label {
            let text = path_text(&self.key_file, "");
            ui.update(l, |l| l.set_text(text));
        }
    }

    fn rate(&self, ui: &mut Ui) {
        let (Some(p), Some(m)) = (self.password, self.meter) else {
            return;
        };
        let text = ui.get(p).map(|t| t.value().to_string()).unwrap_or_default();
        let (value, label) = strength_view(&text, &[]);
        ui.update(m, |m| {
            m.set_value(value);
            m.set_value_text(label)
        });
    }

    fn suggest(&self, ui: &mut Ui) {
        let Some(preset) = self.presets.iter().find(|p| p.name == SUGGESTED) else {
            return;
        };
        let Ok(g) = generate::generate(&preset.recipe) else {
            return;
        };
        for id in [self.password, self.repeat].into_iter().flatten() {
            ui.update(id, |t| t.set_value(g.secret.expose()));
            ui.update(id, |t| t.set_shown(true));
        }
        self.rate(ui);
    }

    pub fn event(&mut self, ui: &mut Ui, e: &Event) -> bool {
        match e {
            Event::DialogClosed(id, r) if self.picking.is_some_and(|(p, _)| p == *id) => {
                self.picking = None;
                let path = r
                    .is(rot_ui::FILE_OK)
                    .then(|| r.paths().into_iter().next())
                    .flatten();
                match path {
                    Some(p) => self.key_file = Some(p),
                    None => {
                        self.key_file = None;
                        if let Some(m) = self.mode {
                            ui.update(m, |m| m.set_value(0));
                        }
                    }
                }
                self.show_key(ui);
                true
            }
            Event::Clicked(w) if self.suggest.is_some_and(|c| c.id() == *w) => {
                self.suggest(ui);
                true
            }
            Event::Changed(w) if self.password.is_some_and(|p| p.id() == *w) => {
                self.rate(ui);
                true
            }
            Event::SelectionChanged(w, i) if self.mode.is_some_and(|m| m.id() == *w) => {
                match i {
                    1 => self.picker(ui, Pick::NewKey),
                    2 => self.picker(ui, Pick::OldKey),
                    _ => {
                        self.key_file = None;
                        self.show_key(ui);
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub fn finish(&self, ui: &Ui) -> Result<Vec<(String, Value)>, &'static str> {
        let text = |id: Option<Id<TextInput>>| {
            id.and_then(|i| ui.get(i))
                .map(|t| t.value().to_string())
                .unwrap_or_default()
        };
        let password = text(self.password);
        let repeat = text(self.repeat);
        let mode = self
            .mode
            .and_then(|m| ui.get(m))
            .map_or(0, RadioGroup::value);
        let hardware = self
            .hardware
            .and_then(|h| ui.get(h))
            .and_then(ComboBox::value)
            .filter(|i| *i > 0);
        if password != repeat {
            return Err("The two passwords differ.");
        }
        if mode != 0 && self.key_file.is_none() {
            return Err("Choose the key file.");
        }
        if password.is_empty() && self.key_file.is_none() && hardware.is_none() {
            return Err("Enter a password, or use a key file or a hardware key.");
        }
        Ok(vec![
            (PASSWORD.to_string(), Value::Text(password)),
            (KEY_MODE.to_string(), Value::Index(Some(mode))),
            (
                KEY_FILE.to_string(),
                Value::Text(path_text(&self.key_file, "")),
            ),
            (HARDWARE.to_string(), Value::Index(hardware)),
        ])
    }
}

pub fn new_key(r: &mut DialogResult, slots: &[Slot]) -> NewKey {
    let password = r.take_text(PASSWORD).unwrap_or_default();
    let key = r.text(KEY_FILE).unwrap_or_default();
    NewKey {
        credentials: Credentials {
            password: (!password.is_empty()).then(|| Secret::new(password)),
            key_file: (!key.is_empty()).then(|| PathBuf::from(key)),
            yubikey: r
                .index(HARDWARE)
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| slots.get(i))
                .copied(),
        },
        generate_key_file: r.index(KEY_MODE) == Some(1),
    }
}
