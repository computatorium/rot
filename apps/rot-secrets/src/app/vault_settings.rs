use rot_core::schema::{PathKind, Ty};
use rot_kdbx::yubikey::Slot;
use rot_ui::StatusReport;
use rot_ui::fields::Field;
use rot_ui::{
    Align, Button, ButtonRole, Checkbox, ComboBox, Container, DialogButton, DialogLogic,
    DialogResult, DialogSpec, DialogWidth, Event, Finish, Id, Label, Layout, LogicOut, Space,
    SpinBox, Switch, TextInput, Tone, Ui, Value, WidgetId, form_field,
};
use rot_vault::edit::VaultSettings;

use super::keyform::{
    HARDWARE, KEY_FILE, KeyForm, PASSWORD, SecurityControls, caption, column, new_key,
};
use super::{Pending, Secrets};
use crate::dialogs;
use crate::worker::{Configure, Req, SettingsView};

const NAME: &str = "name";
const DESCRIPTION: &str = "description";
const USERNAME: &str = "username";
const RECYCLE: &str = "recycle";
const COMPRESS: &str = "compress";
const ITEMS: &str = "items";
const ITEMS_ALL: &str = "items_all";
const SIZE: &str = "size";
const SIZE_ALL: &str = "size_all";
const DISCONNECT: &str = "disconnect";
const MIB: i64 = 1 << 20;
const MAX_ITEMS: f64 = 10_000.0;
const MAX_MIB: f64 = 1_024.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Settings,
    Key,
}

#[derive(Default)]
pub struct SettingsState {
    want: Option<Want>,
    verifying: Option<Box<VaultSettings>>,
}

const NO_KEY: &str = "No key file";
const NO_HARDWARE: &str = "No hardware key";

struct CurrentKey {
    slots: Vec<Slot>,
    problem: Option<String>,
    password: Option<Id<TextInput>>,
    key_file: Option<Field>,
    hardware: Option<Id<ComboBox>>,
}

impl DialogLogic for CurrentKey {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = column(ui, body);
        ui.add(
            col,
            Label::new(
                "Enter the key that opens this vault now. It is checked before anything changes.",
            )
            .tone(Tone::Muted)
            .wrap(true),
            Layout::default(),
        );
        caption(ui, col, "Master password");
        self.password = Some(ui.add(col, TextInput::password(), Layout::default()));
        caption(ui, col, "Key file");
        let key_row = ui.add(
            col,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        self.key_file = Field::add(
            ui,
            key_row,
            &Ty::Path {
                kind: PathKind::File,
                extensions: Vec::new(),
                unset: Some(NO_KEY.to_string()),
            },
            "",
        );
        if !self.slots.is_empty() {
            caption(ui, col, "Hardware key");
            let items = std::iter::once(NO_HARDWARE.to_string()).chain(
                self.slots
                    .iter()
                    .map(|s| format!("YubiKey, slot {}", s.number())),
            );
            self.hardware = Some(ui.add(col, ComboBox::new(items, Some(0)), Layout::default()));
        }
        if let Some(text) = self.problem.take() {
            ui.add(
                col,
                Label::new(text).tone(Tone::Urgent).wrap(true),
                Layout::default(),
            );
        }
        ui.set_focus(self.password.map(|p| p.id()));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match &self.key_file {
            Some(f) if f.handle(ui, e).is_some() => LogicOut::Handled,
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        let password = self
            .password
            .and_then(|p| ui.get(p))
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        let key = self
            .key_file
            .as_ref()
            .and_then(|f| f.value(ui))
            .unwrap_or_default();
        let hardware = self
            .hardware
            .and_then(|h| ui.get(h))
            .and_then(ComboBox::value)
            .filter(|i| *i > 0);
        Finish::Close(vec![
            (PASSWORD.to_string(), Value::Text(password)),
            (KEY_FILE.to_string(), Value::Text(key)),
            (HARDWARE.to_string(), Value::Index(hardware)),
        ])
    }
}

struct Dialog {
    view: SettingsView,
    items: Option<Id<SpinBox>>,
    items_all: Option<Id<Checkbox>>,
    size: Option<Id<SpinBox>>,
    size_all: Option<Id<Checkbox>>,
    name: Option<Id<TextInput>>,
    error: Option<Id<Label>>,
    browsers: Vec<(Id<Button>, Id<Container>, String)>,
    disconnected: Vec<String>,
}

fn to_mib(bytes: i64) -> f64 {
    rot_base::round_step(bytes as f64 / MIB as f64, 1.0).clamp(0.0, MAX_MIB)
}

impl Dialog {
    fn sync(&self, ui: &mut Ui) {
        for (all, spin) in [(self.items_all, self.items), (self.size_all, self.size)] {
            if let (Some(a), Some(s)) = (all, spin) {
                let on = ui.get(a).is_some_and(Checkbox::value);
                ui.set_disabled(s, on);
            }
        }
    }
}

impl Dialog {
    fn build_browsers(&mut self, ui: &mut Ui, col: Id<Container>) {
        ui.add(
            col,
            super::vault_page::heading("Connected browsers"),
            Layout::default(),
        );
        let note = if self.view.browsers.is_empty() {
            "No browser is connected. A browser with the Rot Secrets extension asks to connect the first time it fills."
        } else {
            "A disconnected browser must be approved again before it can fill. Disconnecting takes effect when you save."
        };
        ui.add(
            col,
            Label::new(note).tone(Tone::Muted).wrap(true),
            Layout::default(),
        );
        for b in &self.view.browsers {
            let row = inline(ui, col);
            let text = ui.add(row, Container::new(), Layout::column().grow(1.0));
            ui.add(text, Label::new(b.name.clone()), Layout::default());
            ui.add(
                text,
                Label::new(b.detail.clone()).tone(Tone::Muted).wrap(true),
                Layout::default(),
            );
            let button = ui.add(row, Button::new("Disconnect"), Layout::default());
            self.browsers.push((button, row, b.id.clone()));
        }
    }
}

impl DialogLogic for Dialog {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let s = &self.view.settings;
        let col = column(ui, body);
        ui.add(
            col,
            super::vault_page::heading("General"),
            Layout::default(),
        );
        let grid = dialogs::form(ui, col);
        let text = |ui: &mut Ui, grid: Id<Container>, label: &str, key: &str, value: &str| {
            let control = form_field(ui, grid, label);
            let id = ui.add(
                control,
                TextInput::new().with_value(value),
                Layout::default().grow(1.0),
            );
            ui.set_name(id, key);
            id
        };
        self.name = Some(text(ui, grid, "Name", NAME, &s.name));
        text(ui, grid, "Description", DESCRIPTION, &s.description);
        text(ui, grid, "Default username", USERNAME, &s.default_username);
        let control = form_field(ui, grid, "Recycle bin");
        let recycle = ui.add(
            control,
            Switch::new("Move deleted items to the Trash", s.recycle_bin_enabled),
            Layout::default(),
        );
        ui.set_name(recycle, RECYCLE);
        let control = form_field(ui, grid, "Compression");
        let compress = ui.add(
            control,
            Switch::new("Compress the vault file", s.compression),
            Layout::default(),
        );
        ui.set_name(compress, COMPRESS);
        ui.add(
            col,
            super::vault_page::heading("History"),
            Layout::default(),
        );
        let history = dialogs::form(ui, col);
        let control = form_field(ui, history, "Versions kept");
        let versions = inline(ui, control);
        let items = ui.add(
            versions,
            SpinBox::new(0.0, MAX_ITEMS, f64::from(s.history_max_items.max(0)))
                .step(1.0)
                .suffix(" per item"),
            Layout::default(),
        );
        ui.set_name(items, ITEMS);
        let items_all = ui.add(
            versions,
            Checkbox::new("Keep all", s.history_max_items < 0),
            Layout::default(),
        );
        ui.set_name(items_all, ITEMS_ALL);
        let control = form_field(ui, history, "Size limit");
        let limit = inline(ui, control);
        let size = ui.add(
            limit,
            SpinBox::new(0.0, MAX_MIB, to_mib(s.history_max_size))
                .step(1.0)
                .suffix(" MiB"),
            Layout::default(),
        );
        ui.set_name(size, SIZE);
        let size_all = ui.add(
            limit,
            Checkbox::new("No limit", s.history_max_size < 0),
            Layout::default(),
        );
        ui.set_name(size_all, SIZE_ALL);
        ui.add(
            col,
            super::vault_page::heading("Security"),
            Layout::default(),
        );
        SecurityControls::add(ui, col, self.view.security);
        ui.add(
            col,
            Label::new(
                "Moving the unlock time, or changing the cipher or key derivation, recalibrates the vault when you save.",
            )
            .tone(Tone::Muted)
            .wrap(true),
            Layout::default(),
        );
        self.build_browsers(ui, col);
        let error = ui.add(
            col,
            Label::new("Give the vault a name.")
                .tone(Tone::Urgent)
                .wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        self.items = Some(items);
        self.items_all = Some(items_all);
        self.size = Some(size);
        self.size_all = Some(size_all);
        self.error = Some(error);
        self.sync(ui);
        ui.set_focus(self.name.map(|n| n.id()));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        match e {
            Event::Toggled(w, _)
                if self.items_all.is_some_and(|c| c.id() == *w)
                    || self.size_all.is_some_and(|c| c.id() == *w) =>
            {
                self.sync(ui);
                LogicOut::Handled
            }
            Event::Clicked(w) => {
                let Some((_, row, id)) = self.browsers.iter().find(|(b, _, _)| b.id() == *w) else {
                    return LogicOut::Pass;
                };
                ui.set_hidden(*row, true);
                self.disconnected.push(id.clone());
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        let named = self
            .name
            .and_then(|n| ui.get(n))
            .is_some_and(|t| !t.value().trim().is_empty());
        if !named {
            if let Some(e) = self.error {
                ui.set_hidden(e, false);
            }
            return Finish::Stay;
        }
        Finish::Close(vec![(
            DISCONNECT.to_string(),
            Value::Text(self.disconnected.join("\n")),
        )])
    }
}

fn settings_from(r: &DialogResult, base: &VaultSettings) -> VaultSettings {
    let text = |key: &str, old: &str| r.text(key).map_or_else(|| old.to_string(), str::to_string);
    let items = if r.bool(ITEMS_ALL) == Some(true) {
        -1
    } else {
        r.number(ITEMS).map_or(base.history_max_items, |n| {
            rot_base::round_step(n, 1.0) as i32
        })
    };
    let size = if r.bool(SIZE_ALL) == Some(true) {
        -1
    } else {
        match r.number(SIZE) {
            Some(n) if (n - to_mib(base.history_max_size)).abs() > f64::EPSILON => {
                rot_base::round_step(n, 1.0) as i64 * MIB
            }
            _ => base.history_max_size,
        }
    };
    VaultSettings {
        name: text(NAME, &base.name).trim().to_string(),
        description: text(DESCRIPTION, &base.description),
        default_username: text(USERNAME, &base.default_username),
        history_max_items: items,
        history_max_size: size,
        recycle_bin_enabled: r.bool(RECYCLE).unwrap_or(base.recycle_bin_enabled),
        compression: r.bool(COMPRESS).unwrap_or(base.compression),
    }
}

struct KeyDialog {
    form: KeyForm,
    error: Option<Id<Label>>,
}

impl DialogLogic for KeyDialog {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = column(ui, body);
        ui.add(
            col,
            Label::new(
                "The vault is encrypted again with the new key as soon as you confirm. The old key stops working.",
            )
            .tone(Tone::Muted)
            .wrap(true),
            Layout::default(),
        );
        self.form.build(ui, col);
        let error = ui.add(
            col,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        self.error = Some(error);
        ui.set_focus(self.form.first());
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        if self.form.event(ui, e) {
            LogicOut::Handled
        } else {
            LogicOut::Pass
        }
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        match self.form.finish(ui) {
            Ok(values) => Finish::Close(values),
            Err(p) => {
                if let Some(e) = self.error {
                    ui.update(e, |l| l.set_text(p));
                    ui.set_hidden(e, false);
                }
                Finish::Stay
            }
        }
    }
}

impl Secrets {
    pub(crate) fn settings_request(&mut self, ui: &mut Ui, want: Want) {
        if !self.vault_ready(ui) {
            return;
        }
        self.settings.want = Some(want);
        self.vault_send(ui, Req::Settings);
    }

    pub(crate) fn settings_loaded(&mut self, ui: &mut Ui, view: SettingsView) {
        match self.settings.want.take() {
            Some(Want::Settings) => {
                let spec = DialogSpec::with_logic(
                    "Vault settings",
                    Box::new(Dialog {
                        view: SettingsView {
                            settings: view.settings.clone(),
                            security: view.security,
                            browsers: view.browsers.clone(),
                        },
                        items: None,
                        items_all: None,
                        size: None,
                        size_all: None,
                        name: None,
                        error: None,
                        browsers: Vec::new(),
                        disconnected: Vec::new(),
                    }),
                )
                .width(DialogWidth::Normal)
                .button(DialogButton::new(
                    dialogs::CANCEL,
                    "Cancel",
                    ButtonRole::Cancel,
                ))
                .button(DialogButton::new(
                    dialogs::OK,
                    "Save",
                    ButtonRole::Primary,
                ));
                self.open(ui, spec, Pending::Settings(Box::new(view)));
            }
            Some(Want::Key) => self.change_key_ask(ui, Box::new(view.settings), None),
            None => {}
        }
    }

    fn change_key_ask(
        &mut self,
        ui: &mut Ui,
        settings: Box<VaultSettings>,
        problem: Option<String>,
    ) {
        let logic = CurrentKey {
            slots: self.unlock_slots().to_vec(),
            problem,
            password: None,
            key_file: None,
            hardware: None,
        };
        let spec = DialogSpec::with_logic("Confirm the current key", Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                dialogs::CANCEL,
                "Cancel",
                ButtonRole::Cancel,
            ))
            .button(DialogButton::new(
                dialogs::OK,
                "Continue",
                ButtonRole::Primary,
            ));
        self.open(ui, spec, Pending::CurrentKey(settings));
    }

    pub(crate) fn current_key_done(
        &mut self,
        ui: &mut Ui,
        settings: Box<VaultSettings>,
        r: &mut DialogResult,
    ) {
        if !r.is(dialogs::OK) {
            return;
        }
        let slots = self.unlock_slots().to_vec();
        let credentials = new_key(r, &slots).credentials;
        self.settings.verifying = Some(settings);
        self.say(ui, "Checking the current key\u{2026}");
        self.vault_send(ui, Req::Verify(credentials));
    }

    pub(crate) fn change_key_rejected(&mut self, ui: &mut Ui, text: &str) {
        if let Some(settings) = self.settings.verifying.take() {
            self.change_key_ask(ui, settings, Some(text.to_string()));
        }
    }

    pub(crate) fn change_key_verified(&mut self, ui: &mut Ui) {
        let Some(settings) = self.settings.verifying.take() else {
            return;
        };
        let presets = rot_vault::generate::presets_from_config(&self.config.generator.presets);
        let logic = KeyDialog {
            form: KeyForm::new(presets, self.unlock_slots().to_vec(), true),
            error: None,
        };
        let spec = DialogSpec::with_logic("Change the master key", Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                dialogs::CANCEL,
                "Cancel",
                ButtonRole::Cancel,
            ))
            .button(DialogButton::new(
                dialogs::OK,
                "Change key",
                ButtonRole::Primary,
            ));
        self.open(ui, spec, Pending::ChangeKey(settings));
    }

    pub(crate) fn settings_done(&mut self, ui: &mut Ui, view: SettingsView, r: &DialogResult) {
        if !r.is(dialogs::OK) {
            return;
        }
        let settings = settings_from(r, &view.settings);
        let tuning = SecurityControls::tuning(r, view.security);
        let disconnect: Vec<String> = r
            .text(DISCONNECT)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        if !disconnect.is_empty() {
            self.vault_send(ui, Req::DisconnectBrowsers(disconnect));
        }
        self.vault_send(
            ui,
            Req::Configure(Box::new(Configure {
                settings,
                tuning,
                key: None,
            })),
        );
    }

    pub(crate) fn change_key_done(
        &mut self,
        ui: &mut Ui,
        settings: VaultSettings,
        r: &mut DialogResult,
    ) {
        if !r.is(dialogs::OK) {
            return;
        }
        let slots = self.unlock_slots().to_vec();
        let key = new_key(r, &slots);
        self.say(ui, "Changing the master key. This takes a moment.");
        self.vault_send(
            ui,
            Req::Configure(Box::new(Configure {
                settings,
                tuning: None,
                key: Some(key),
            })),
        );
    }
}

fn inline(ui: &mut Ui, parent: Id<Container>) -> Id<Container> {
    ui.add(
        parent,
        Container::new(),
        Layout::row().gap(Space::Sm).align(Align::Center),
    )
}
