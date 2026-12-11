use rot_ui::StatusReport;
use std::path::PathBuf;

use rot_core::schema::{PathKind, Ty};
use rot_kdbx::yubikey::{self, KeyInfo, Slot};
use rot_sys::secret::Secret;
use rot_ui::fields::Field;
use rot_ui::{
    Align, Button, ButtonStyle, ComboBox, Container, Event, FileDialog, Id, Justify, Label, Layout,
    Progress, Space, TextInput, Tone, Ui,
};

use super::vault_page::{Phase, set_heading};
use super::{Pending, Secrets};
use crate::worker::{Quick, Req};
use rot_vault::unlock::Credentials;

const TITLE: &str = "Secrets";
const NO_KEY: &str = "No hardware key";
const STORED_KEY_FILE: &str = "No key file";

pub struct KeyFound(pub Option<KeyInfo>);

pub struct Unlock {
    root: Id<Container>,
    title: Id<Label>,
    subtitle: Id<Label>,
    recent: Id<ComboBox>,
    recent_row: Id<Container>,
    other: Id<Button>,
    password: Id<TextInput>,
    key_file: Option<Field>,
    hardware_row: Id<Container>,
    hardware: Id<ComboBox>,
    slots: Vec<Slot>,
    progress: Id<Progress>,
    error: Id<Label>,
    submit: Id<Button>,
    quick: Id<Button>,
    create: Id<Button>,
    paths: Vec<String>,
    path: Option<PathBuf>,
}

fn row() -> Layout {
    Layout::row().gap(Space::Sm).align(Align::Center)
}

fn caption(ui: &mut Ui, parent: Id<Container>, text: &str) {
    ui.add(
        parent,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
}

impl Unlock {
    pub fn build(ui: &mut Ui, parent: Id<Container>) -> Unlock {
        let m = ui.theme().metrics;
        let root = ui.add(
            parent,
            Container::new(),
            Layout::column()
                .align(Align::Center)
                .justify(Justify::Center)
                .grow(1.0),
        );
        let card = ui.add(
            root,
            Container::new(),
            Layout::column()
                .gap(Space::Md)
                .pad(Space::Xl)
                .align(Align::Stretch)
                .width(m.dialog_normal),
        );
        let look = ui.theme().panel();
        ui.set_look(card, look);
        let title = ui.add(card, super::vault_page::heading(TITLE), Layout::default());
        let subtitle = ui.add(card, Label::new("").wrap(true), Layout::default());
        let recent_row = ui.add(card, Container::new(), row());
        let recent = ui.add(
            recent_row,
            ComboBox::new(Vec::<String>::new(), None),
            Layout::default().grow(1.0),
        );
        let other = ui.add(
            recent_row,
            Button::new("Open another\u{2026}").style(ButtonStyle::Compact),
            Layout::default(),
        );
        caption(ui, card, "Master password");
        let password = ui.add(card, TextInput::password(), Layout::default());
        caption(ui, card, "Key file");
        let key_row = ui.add(card, Container::new(), row());
        let key_file = Field::add(
            ui,
            key_row,
            &Ty::Path {
                kind: PathKind::File,
                extensions: Vec::new(),
                unset: Some(STORED_KEY_FILE.to_string()),
            },
            "",
        );
        let hardware_row = ui.add(card, Container::new(), Layout::column().gap(Space::Xs));
        caption(ui, hardware_row, "Hardware key");
        let hardware = ui.add(
            hardware_row,
            ComboBox::new([NO_KEY], Some(0)),
            Layout::default(),
        );
        ui.set_hidden(hardware_row, true);
        let status = ui.add(
            card,
            Container::new(),
            Layout::column().align(Align::Stretch).min_h(m.control_h),
        );
        let progress = ui.add(
            status,
            Progress::new().indeterminate(true),
            Layout::default(),
        );
        ui.set_hidden(progress, true);
        let error = ui.add(
            status,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        let actions = ui.add(card, Container::new(), row().justify(Justify::End));
        let create = ui.add(
            actions,
            Button::new("Create a vault\u{2026}"),
            Layout::default(),
        );
        let quick = ui.add(actions, Button::new("Quick unlock"), Layout::default());
        ui.set_hidden(quick, true);
        let submit = ui.add(
            actions,
            Button::new("Unlock").style(ButtonStyle::Primary),
            Layout::default(),
        );
        Unlock {
            root,
            title,
            subtitle,
            recent,
            recent_row,
            other,
            password,
            key_file,
            hardware_row,
            hardware,
            slots: Vec::new(),
            progress,
            error,
            submit,
            quick,
            create,
            paths: Vec::new(),
            path: None,
        }
    }

    pub fn root(&self) -> Id<Container> {
        self.root
    }
}

impl Secrets {
    fn unlock_key_value(&self, ui: &Ui) -> String {
        self.unlock
            .key_file
            .as_ref()
            .and_then(|f| f.value(ui))
            .unwrap_or_default()
    }

    pub(crate) fn unlock_show(&mut self, ui: &mut Ui) {
        let mut paths: Vec<String> = self.state.recent.iter().map(|r| r.path.clone()).collect();
        let configured = self.config.vault.path.clone();
        if !configured.is_empty() && !paths.contains(&configured) {
            paths.insert(0, configured.clone());
        }
        if let Some(p) = &self.unlock.path {
            let p = p.display().to_string();
            if !paths.contains(&p) {
                paths.insert(0, p);
            }
        }
        let current = self
            .unlock
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| paths.first().cloned());
        self.unlock.path = current.as_ref().map(PathBuf::from);
        let names: Vec<String> = paths.iter().map(|p| self.vault_name(p)).collect();
        let labels: Vec<String> = paths
            .iter()
            .zip(&names)
            .map(|(p, n)| {
                let shared = names.iter().filter(|o| *o == n).count() > 1;
                unlock_label(p, n, shared)
            })
            .collect();
        let at = current
            .as_ref()
            .and_then(|c| paths.iter().position(|p| p == c));
        ui.update(self.unlock.recent, |c| {
            c.set_items(labels) | c.set_value(at)
        });
        self.unlock.paths = paths;
        ui.set_hidden(self.unlock.recent_row, self.unlock.paths.is_empty());
        self.unlock_describe(ui);
        ui.update(self.unlock.password, |t| t.set_value(""));
        ui.set_hidden(self.unlock.progress, true);
        ui.set_hidden(self.unlock.error, true);
        ui.set_disabled(self.unlock.submit, self.unlock.path.is_none());
        ui.set_disabled(self.unlock.password, self.unlock.path.is_none());
        ui.set_hidden(self.unlock.root(), false);
        self.unlock_load_key_file(ui);
    }

    fn unlock_describe(&mut self, ui: &mut Ui) {
        let (title, text) = match &self.unlock.path {
            Some(p) => (
                self.vault_name(&p.display().to_string()),
                p.display().to_string(),
            ),
            None => (
                TITLE.to_string(),
                "Create a vault, or open one you already have.".to_string(),
            ),
        };
        ui.update(self.unlock.title, |l| set_heading(l, &title));
        ui.update(self.unlock.subtitle, |l| l.set_text(text));
        self.unlock_quick_offer(ui);
    }

    fn unlock_load_key_file(&mut self, ui: &mut Ui) {
        let stored = if self.config.vault.remember_key_file {
            self.unlock
                .path
                .as_ref()
                .and_then(|p| self.state.find(&p.display().to_string()))
                .map(|r| r.key_file.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let value = if stored.is_empty() {
            self.config.vault.key_file.clone()
        } else {
            stored
        };
        if let Some(f) = &self.unlock.key_file {
            f.set(ui, &value);
        }
    }

    pub(crate) fn unlock_slots(&self) -> &[Slot] {
        &self.unlock.slots
    }

    pub(crate) fn unlock_focus(&mut self, ui: &mut Ui) {
        if self.unlock.path.is_some() {
            ui.set_focus(Some(self.unlock.password.id()));
        } else {
            ui.set_focus(Some(self.unlock.create.id()));
        }
    }

    pub(crate) fn unlock_hide(&mut self, ui: &mut Ui) {
        ui.set_hidden(self.unlock.root(), true);
    }

    pub(crate) fn unlock_pick_vault(&mut self, ui: &mut Ui) {
        let d = FileDialog::open()
            .title("Open a vault")
            .filter("KeePass vaults", &["*.kdbx"])
            .filter("All files", &["*"]);
        let id = ui.open_file_dialog(d);
        self.tag(id, Pending::OpenVault);
    }

    pub(crate) fn choose_vault(&mut self, ui: &mut Ui, path: PathBuf) {
        if self.vault.phase != Phase::Locked {
            self.vault_lock(ui, "", false);
        }
        self.unlock.path = Some(path);
        self.unlock_show(ui);
        self.unlock_focus(ui);
    }

    pub(crate) fn unlock_detect_key(&mut self, ui: &mut Ui) {
        let started = self
            .waker
            .as_ref()
            .map(|w| w.spawn_job("secrets-key", || KeyFound(yubikey::detect().ok().flatten())));
        if let Some(Err(e)) = started {
            self.problem(ui, format!("Cannot start a worker thread: {e}"));
        }
    }

    pub(crate) fn unlock_key_found(&mut self, ui: &mut Ui, found: KeyFound) {
        let Some(info) = found.0 else {
            return;
        };
        let slots: Vec<Slot> = [Slot::One, Slot::Two]
            .into_iter()
            .filter(|s| info.configured(*s))
            .collect();
        if slots.is_empty() {
            return;
        }
        let mut items = vec![NO_KEY.to_string()];
        items.extend(
            slots
                .iter()
                .map(|s| format!("YubiKey, slot {}", s.number())),
        );
        ui.update(self.unlock.hardware, |c| {
            c.set_items(items) | c.set_value(Some(0))
        });
        ui.set_hidden(self.unlock.hardware_row, false);
        self.unlock.slots = slots;
    }

    pub(crate) fn unlock_failed(&mut self, ui: &mut Ui, message: &str) {
        ui.set_hidden(self.unlock.progress, true);
        ui.update(self.unlock.error, |l| l.set_text(message));
        ui.set_hidden(self.unlock.error, false);
        ui.set_disabled(self.unlock.submit, false);
        ui.set_disabled(self.unlock.password, false);
        ui.set_focus(Some(self.unlock.password.id()));
        self.unlock_describe(ui);
    }

    fn unlock_submit(&mut self, ui: &mut Ui) {
        let Some(path) = self.unlock.path.clone() else {
            return;
        };
        if self.vault.phase == Phase::Opening {
            return;
        }
        let typed = ui
            .get(self.unlock.password)
            .map(|t| t.value().to_string())
            .unwrap_or_default();
        let password = (!typed.is_empty()).then(|| Secret::new(typed));
        let key = self.unlock_key_value(ui);
        let key_file = (!key.is_empty()).then(|| PathBuf::from(key));
        let yubikey = ui
            .get(self.unlock.hardware)
            .and_then(ComboBox::value)
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.unlock.slots.get(i))
            .copied();
        if password.is_none() && key_file.is_none() && yubikey.is_none() {
            self.unlock_failed(ui, "Enter your master password or choose a key file.");
            return;
        }
        ui.set_hidden(self.unlock.error, true);
        ui.set_hidden(self.unlock.progress, false);
        ui.set_disabled(self.unlock.submit, true);
        ui.set_disabled(self.unlock.password, true);
        self.vault.phase = Phase::Opening;
        self.vault.opening_key_file = key_file.clone();
        self.vault_send(
            ui,
            Req::Open {
                path,
                credentials: Credentials {
                    password,
                    key_file,
                    yubikey,
                },
                backup: self.config.vault.backup.clone(),
                agent: self.config.ssh.agent_from_vault,
                quick: if self.config.lock.quick_unlock {
                    Quick::For(self.config.lock.quick_hours)
                } else {
                    Quick::Off
                },
            },
        );
    }

    fn unlock_quick(&mut self, ui: &mut Ui) {
        let Some(path) = self.unlock.path.clone() else {
            return;
        };
        if self.vault.phase == Phase::Opening {
            return;
        }
        ui.set_hidden(self.unlock.error, true);
        ui.set_hidden(self.unlock.progress, false);
        ui.set_disabled(self.unlock.submit, true);
        ui.set_disabled(self.unlock.quick, true);
        self.vault.phase = Phase::Opening;
        ui.update(self.unlock.subtitle, |l| {
            l.set_text("Touch the fingerprint reader.")
        });
        self.vault_send(
            ui,
            Req::QuickOpen {
                path,
                backup: self.config.vault.backup.clone(),
                agent: self.config.ssh.agent_from_vault,
            },
        );
    }

    pub(crate) fn unlock_quick_offer(&mut self, ui: &mut Ui) {
        let offered = self.config.lock.quick_unlock
            && self
                .unlock
                .path
                .as_deref()
                .is_some_and(|p| self.vault.worker.quick_ready(p));
        ui.set_hidden(self.unlock.quick, !offered);
        ui.set_disabled(self.unlock.quick, false);
        if self.vault.phase == Phase::Locked {
            let field = if offered {
                "Locked; quick unlock available"
            } else {
                "Locked"
            };
            ui.update(self.status, |s| s.set_field("vault", field));
        }
    }

    pub(crate) fn unlock_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        if let Some(f) = &self.unlock.key_file
            && f.handle(ui, &e).is_some()
        {
            return None;
        }
        match e {
            Event::SelectionChanged(w, i) if w == self.unlock.recent.id() => {
                if let Some(p) = self.unlock.paths.get(i) {
                    self.unlock.path = Some(PathBuf::from(p));
                    self.unlock_describe(ui);
                    self.unlock_load_key_file(ui);
                    ui.set_disabled(self.unlock.submit, false);
                    ui.set_disabled(self.unlock.password, false);
                }
                None
            }
            Event::Clicked(w) if w == self.unlock.other.id() => {
                self.unlock_pick_vault(ui);
                None
            }
            Event::Clicked(w) if w == self.unlock.create.id() => {
                self.create_open(ui);
                None
            }
            Event::Clicked(w) if w == self.unlock.submit.id() => {
                self.unlock_submit(ui);
                None
            }
            Event::Clicked(w) if w == self.unlock.quick.id() => {
                self.unlock_quick(ui);
                None
            }
            Event::Submitted(w) if w == self.unlock.password.id() => {
                self.unlock_submit(ui);
                None
            }
            other => Some(other),
        }
    }

    pub(crate) fn vault_name(&self, path: &str) -> String {
        self.state
            .find(path)
            .map(|r| r.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| stem(path))
    }

    pub(crate) fn unlock_named(&mut self, path: &str, name: &str) {
        if self.state.name(path, name)
            && let Err(e) = self.state.save()
        {
            report_state_error(&e);
        }
    }

    pub(crate) fn unlock_remember(&mut self, path: &str, key_file: &str) {
        let keep = if self.config.vault.remember_key_file {
            key_file
        } else {
            ""
        };
        self.state.remember(path, keep);
        if let Err(e) = self.state.save() {
            report_state_error(&e);
        }
    }
}

fn report_state_error(e: &anyhow::Error) {
    eprintln!("rot-secrets: cannot remember the vault: {e:#}");
}

fn stem(path: &str) -> String {
    std::path::Path::new(path)
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string()
}

fn unlock_label(path: &str, name: &str, shared: bool) -> String {
    if !shared {
        return name.to_string();
    }
    match std::path::Path::new(path)
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
    {
        Some(dir) => format!("{name}  ({dir})"),
        None => name.to_string(),
    }
}
