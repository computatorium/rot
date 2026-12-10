use std::path::PathBuf;

use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, ButtonRole, ButtonStyle, Container, DialogButton, DialogId, DialogLogic,
    DialogResult, DialogSpec, DialogWidth, Event, FileDialog, Finish, Id, Label, Layout,
    LevelMeter, LogicOut, RadioGroup, Space, TextInput, Tone, Ui, Value, WidgetId,
};
use rot_vault::generate::{self, Preset};

use super::vault_page::{Phase, strength_view};
use super::worker::{Credentials, Req};
use super::{Pending, Secrets};
use crate::dialogs;

const NAME: &str = "name";
const LOCATION: &str = "location";
const PASSWORD: &str = "password";
const KEY_MODE: &str = "key_mode";
const KEY_FILE: &str = "key_file";
const SUGGESTED: &str = "Memorable";
const DEFAULT_NAME: &str = "Passwords";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Location,
    NewKey,
    OldKey,
}

struct Wizard {
    presets: Vec<Preset>,
    name: Option<Id<TextInput>>,
    where_: Option<Id<Label>>,
    choose: Option<Id<Button>>,
    password: Option<Id<TextInput>>,
    repeat: Option<Id<TextInput>>,
    meter: Option<Id<LevelMeter>>,
    suggest: Option<Id<Button>>,
    mode: Option<Id<RadioGroup>>,
    key_label: Option<Id<Label>>,
    error: Option<Id<Label>>,
    location: Option<PathBuf>,
    key_file: Option<PathBuf>,
    picking: Option<(DialogId, Pick)>,
}

fn caption(ui: &mut Ui, parent: WidgetId, text: &str) {
    ui.add(
        parent,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
}

fn short(path: &Option<PathBuf>, empty: &str) -> String {
    path.as_ref()
        .map_or_else(|| empty.to_string(), |p| p.display().to_string())
}

impl Wizard {
    fn picker(&mut self, ui: &mut Ui, what: Pick) {
        let spec = match what {
            Pick::Location => {
                let name = self
                    .name
                    .and_then(|n| ui.get(n))
                    .map(|t| t.value().trim().to_string())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| DEFAULT_NAME.to_string());
                FileDialog::save(format!("{name}.kdbx"))
                    .title("Where to keep the vault")
                    .filter("KeePass vaults", &["*.kdbx"])
            }
            Pick::NewKey => FileDialog::save("Vault.keyx")
                .title("Save the new key file")
                .filter("Key files", &["*.keyx", "*.key"]),
            Pick::OldKey => FileDialog::open()
                .title("Choose a key file")
                .filter("All files", &["*"]),
        };
        self.picking = Some((ui.open_file_dialog(spec), what));
    }

    fn fail(&self, ui: &mut Ui, text: &str) {
        if let Some(e) = self.error {
            ui.update(e, |l| l.set_text(text));
            ui.set_hidden(e, false);
        }
    }

    fn show_key(&self, ui: &mut Ui) {
        if let Some(l) = self.key_label {
            let text = short(&self.key_file, "");
            ui.update(l, |l| l.set_text(text));
        }
    }

    fn mode_value(&self, ui: &Ui) -> usize {
        self.mode
            .and_then(|m| ui.get(m))
            .map_or(0, RadioGroup::value)
    }

    fn picked(&mut self, ui: &mut Ui, what: Pick, r: &DialogResult) {
        let path = r
            .is(rot_ui::FILE_OK)
            .then(|| r.paths().into_iter().next())
            .flatten();
        match what {
            Pick::Location => {
                if let Some(p) = path {
                    self.location = Some(p);
                }
                if let Some(l) = self.where_ {
                    let text = short(&self.location, "Not chosen yet");
                    ui.update(l, |l| l.set_text(text));
                }
            }
            Pick::NewKey | Pick::OldKey => {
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
            }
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
}

impl DialogLogic for Wizard {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = ui.add(
            body,
            Container::new(),
            Layout::column().gap(Space::Sm).align(Align::Stretch),
        );
        caption(ui, col.id(), "Name");
        self.name = Some(ui.add(
            col,
            TextInput::new().with_value(DEFAULT_NAME),
            Layout::default(),
        ));
        caption(ui, col.id(), "Location");
        let row = ui.add(
            col,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        self.where_ = Some(ui.add(
            row,
            Label::new("Not chosen yet").tone(Tone::Muted),
            Layout::default().grow(1.0),
        ));
        self.choose = Some(ui.add(
            row,
            Button::new("Choose\u{2026}").style(ButtonStyle::Compact),
            Layout::default(),
        ));
        caption(ui, col.id(), "Master password");
        let pw = ui.add(
            col,
            TextInput::password().placeholder("Master password"),
            Layout::default(),
        );
        self.password = Some(pw);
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
        caption(ui, col.id(), "Key file");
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
        let error = ui.add(
            col,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        self.error = Some(error);
        self.rate(ui);
        ui.set_focus(self.name.map(|n| n.id()));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::DialogClosed(id, r) if self.picking.is_some_and(|(p, _)| p == *id) => {
                if let Some((_, what)) = self.picking.take() {
                    self.picked(ui, what, r);
                }
                LogicOut::Handled
            }
            Event::Clicked(w) if self.choose.is_some_and(|c| c.id() == *w) => {
                self.picker(ui, Pick::Location);
                LogicOut::Handled
            }
            Event::Clicked(w) if self.suggest.is_some_and(|c| c.id() == *w) => {
                self.suggest(ui);
                LogicOut::Handled
            }
            Event::Changed(w) if self.password.is_some_and(|p| p.id() == *w) => {
                self.rate(ui);
                LogicOut::Handled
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
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != dialogs::OK {
            return Finish::Close(Vec::new());
        }
        let text = |id: Option<Id<TextInput>>| {
            id.and_then(|i| ui.get(i))
                .map(|t| t.value().to_string())
                .unwrap_or_default()
        };
        let name = text(self.name).trim().to_string();
        let password = text(self.password);
        let repeat = text(self.repeat);
        let mode = self.mode_value(ui);
        let problem = if name.is_empty() {
            Some("Give the vault a name.")
        } else if self.location.is_none() {
            Some("Choose where to keep the vault.")
        } else if password != repeat {
            Some("The two passwords differ.")
        } else if password.is_empty() && self.key_file.is_none() {
            Some("Enter a password, or use a key file.")
        } else if mode != 0 && self.key_file.is_none() {
            Some("Choose the key file.")
        } else {
            None
        };
        if let Some(p) = problem {
            self.fail(ui, p);
            return Finish::Stay;
        }
        Finish::Close(vec![
            (NAME.to_string(), Value::Text(name)),
            (LOCATION.to_string(), Value::Text(short(&self.location, ""))),
            (PASSWORD.to_string(), Value::Text(password)),
            (KEY_MODE.to_string(), Value::Index(Some(mode))),
            (KEY_FILE.to_string(), Value::Text(short(&self.key_file, ""))),
        ])
    }
}

impl Secrets {
    pub(crate) fn create_open(&mut self, ui: &mut Ui) {
        let wizard = Wizard {
            presets: generate::presets_from_config(&self.config.generator.presets),
            name: None,
            where_: None,
            choose: None,
            password: None,
            repeat: None,
            meter: None,
            suggest: None,
            mode: None,
            key_label: None,
            error: None,
            location: None,
            key_file: None,
            picking: None,
        };
        let spec = DialogSpec::with_logic("Create a vault", Box::new(wizard))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                dialogs::CANCEL,
                "Cancel",
                ButtonRole::Cancel,
            ))
            .button(DialogButton::new(
                dialogs::OK,
                "Create",
                ButtonRole::Primary,
            ));
        self.open(ui, spec, Pending::CreateVault);
    }

    pub(crate) fn create_done(&mut self, ui: &mut Ui, r: &mut DialogResult) {
        if !r.is(dialogs::OK) {
            return;
        }
        let name = r.text(NAME).unwrap_or_default().to_string();
        let location = PathBuf::from(r.text(LOCATION).unwrap_or_default());
        let password = r.take_text(PASSWORD).unwrap_or_default();
        let generate_key_file = r.index(KEY_MODE) == Some(1);
        let key = r.text(KEY_FILE).unwrap_or_default();
        let key_file = (!key.is_empty()).then(|| PathBuf::from(key));
        if self.vault.phase != Phase::Locked {
            self.vault_lock(ui, "");
        }
        self.vault.phase = Phase::Opening;
        self.vault.opening_key_file = key_file.clone();
        self.say(ui, "Creating the vault. This takes a moment.");
        self.vault_send(
            ui,
            Req::Create {
                path: location,
                name,
                credentials: Credentials {
                    password: (!password.is_empty()).then(|| Secret::new(password)),
                    key_file,
                    yubikey: None,
                },
                generate_key_file,
                backup: self.config.vault.backup.clone(),
            },
        );
    }
}
