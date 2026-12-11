use rot_ui::StatusReport;
use std::path::PathBuf;

use rot_kdbx::Cipher;
use rot_kdbx::yubikey::Slot;
use rot_ui::{
    Align, Button, ButtonRole, ButtonStyle, Container, DialogButton, DialogId, DialogLogic,
    DialogResult, DialogSpec, DialogWidth, Event, FileDialog, Finish, Id, Label, Layout, LogicOut,
    TextInput, Tone, Ui, Value, WidgetId,
};
use rot_vault::generate::{self, Preset};
use rot_vault::unlock::{KdfKind, Security};

use super::keyform::{self, KeyForm, SecurityControls, caption, column, path_text};
use super::vault_page::Phase;
use super::{Pending, Secrets};
use crate::dialogs;
use crate::worker::Req;

const NAME: &str = "name";
const LOCATION: &str = "location";
const DEFAULT_NAME: &str = "Passwords";
const DEFAULTS: Security = Security {
    cipher: Cipher::ChaCha20,
    kdf: KdfKind::Argon2id,
};

struct Wizard {
    form: KeyForm,
    name: Option<Id<TextInput>>,
    where_: Option<Id<Label>>,
    choose: Option<Id<Button>>,
    advanced: Option<Id<Button>>,
    options: Option<Id<Container>>,
    error: Option<Id<Label>>,
    expanded: bool,
    location: Option<PathBuf>,
    picking: Option<DialogId>,
}

impl Wizard {
    fn picker(&mut self, ui: &mut Ui) {
        let name = self
            .name
            .and_then(|n| ui.get(n))
            .map(|t| t.value().trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| DEFAULT_NAME.to_string());
        let spec = FileDialog::save(format!("{name}.kdbx"))
            .title("Where to keep the vault")
            .filter("KeePass vaults", &["*.kdbx"]);
        self.picking = Some(ui.open_file_dialog(spec));
    }

    fn fail(&self, ui: &mut Ui, text: &str) {
        if let Some(e) = self.error {
            ui.update(e, |l| l.set_text(text));
            ui.set_hidden(e, false);
        }
    }

    fn toggle_advanced(&mut self, ui: &mut Ui) {
        self.expanded = !self.expanded;
        if let Some(o) = self.options {
            ui.set_hidden(o, !self.expanded);
        }
    }

    fn located(&mut self, ui: &mut Ui, r: &DialogResult) {
        if r.is(rot_ui::FILE_OK)
            && let Some(p) = r.paths().into_iter().next()
        {
            self.location = Some(p);
        }
        if let Some(l) = self.where_ {
            let text = path_text(&self.location, "Not chosen yet");
            ui.update(l, |l| l.set_text(text));
        }
    }
}

impl DialogLogic for Wizard {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = column(ui, body);
        caption(ui, col, "Name");
        self.name = Some(ui.add(
            col,
            TextInput::new().with_value(DEFAULT_NAME),
            Layout::default(),
        ));
        caption(ui, col, "Location");
        let row = ui.add(
            col,
            Container::new(),
            Layout::row().gap(rot_ui::Space::Sm).align(Align::Center),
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
        self.form.build(ui, col);
        self.advanced = Some(ui.add(
            col,
            Button::new("Advanced options").style(ButtonStyle::Compact),
            Layout::default().align_self(Align::Start),
        ));
        let options = column(ui, col);
        SecurityControls::add(ui, options, DEFAULTS);
        ui.set_hidden(options, true);
        self.options = Some(options);
        let error = ui.add(
            col,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        self.error = Some(error);
        ui.set_focus(self.name.map(|n| n.id()));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::DialogClosed(id, r) if self.picking == Some(*id) => {
                self.picking = None;
                self.located(ui, r);
                LogicOut::Handled
            }
            Event::Clicked(w) if self.choose.is_some_and(|c| c.id() == *w) => {
                self.picker(ui);
                LogicOut::Handled
            }
            Event::Clicked(w) if self.advanced.is_some_and(|c| c.id() == *w) => {
                self.toggle_advanced(ui);
                LogicOut::Handled
            }
            other if self.form.event(ui, other) => LogicOut::Handled,
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, button: u32) -> Finish {
        if button != dialogs::OK {
            return Finish::Close(Vec::new());
        }
        let name = self
            .name
            .and_then(|n| ui.get(n))
            .map(|t| t.value().trim().to_string())
            .unwrap_or_default();
        let problem = if name.is_empty() {
            Some("Give the vault a name.")
        } else if self.location.is_none() {
            Some("Choose where to keep the vault.")
        } else {
            None
        };
        if let Some(p) = problem {
            self.fail(ui, p);
            return Finish::Stay;
        }
        match self.form.finish(ui) {
            Ok(mut values) => {
                values.push((NAME.to_string(), Value::Text(name)));
                values.push((
                    LOCATION.to_string(),
                    Value::Text(path_text(&self.location, "")),
                ));
                Finish::Close(values)
            }
            Err(p) => {
                self.fail(ui, p);
                Finish::Stay
            }
        }
    }
}

impl Secrets {
    pub(crate) fn create_open(&mut self, ui: &mut Ui) {
        let presets: Vec<Preset> = generate::presets_from_config(&self.config.generator.presets);
        let slots: Vec<Slot> = self.unlock_slots().to_vec();
        let wizard = Wizard {
            form: KeyForm::new(presets, slots, false),
            name: None,
            where_: None,
            choose: None,
            advanced: None,
            options: None,
            error: None,
            expanded: false,
            location: None,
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
        let path = PathBuf::from(r.text(LOCATION).unwrap_or_default());
        let slots = self.unlock_slots().to_vec();
        let key = keyform::new_key(r, &slots);
        let tuning = SecurityControls::tuning(r, DEFAULTS);
        if self.vault.phase != Phase::Locked {
            self.vault_lock(ui, "", false);
        }
        self.vault.phase = Phase::Opening;
        self.vault.opening_key_file = key.credentials.key_file.clone();
        self.say(ui, "Creating the vault. This takes a moment.");
        self.vault_send(
            ui,
            Req::Create {
                path,
                name,
                key,
                tuning,
                backup: self.config.vault.backup.clone(),
            },
        );
    }
}
