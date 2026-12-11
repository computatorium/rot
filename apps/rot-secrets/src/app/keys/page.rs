use crate::cmd::Command;
use rot_ui::StatusReport;
use std::path::PathBuf;

use rot_sys::secret::Secret;
use rot_ui::{
    Align, Column, ColumnWidth, Container, DialogResult, Event, FILE_OK, FileDialog, Id, Label,
    Layout, MESSAGE_CONFIRM, MessageDialog, Space, Table, Tabs, Tone, ToolItem, Toolbar, Ui,
};

use super::backend::{self, GpgKey, GpgParams, SshKey, SshParams, SshState};
use super::vault::VaultTab;
use crate::app::keyring::Tbl;
use crate::app::keyring::model::{TextRows, key_of, set_rows};
use crate::app::{Page, Pending, Secrets};
use crate::dialogs;

pub enum Reload {
    Ssh,
    Gpg,
}

pub enum Work {
    Ssh(Result<SshState, String>),
    Gpg(Result<Vec<GpgKey>, String>),
    Done(String, Reload),
    Failed(String),
    Public(Result<Vec<u8>, String>),
}

pub struct KeysPage {
    tabs: Id<Tabs>,
    toolbar: Id<Toolbar>,
    note: Id<Label>,
    ssh_box: Id<Container>,
    gpg_box: Id<Container>,
    ssh: Id<Tbl>,
    gpg: Id<Tbl>,
    pub(super) vault: VaultTab,
    info: Id<Label>,
    ssh_keys: Vec<SshKey>,
    gpg_keys: Vec<GpgKey>,
    loaded: [bool; 2],
    tab: usize,
}

fn tool(command: &str, label: &str) -> ToolItem {
    ToolItem::new(command, label)
}

fn tab_tools(tab: usize) -> Vec<ToolItem> {
    if tab == 2 {
        vec![
            tool("key.agent", "Load into agent"),
            tool("key.agent_remove", "Unload from agent"),
        ]
    } else if tab == 0 {
        vec![
            tool("key.generate", "Generate key"),
            tool("key.copy", "Copy public key"),
            tool("key.agent", "Add to agent"),
            tool("key.agent_remove", "Remove from agent"),
            tool("key.delete", "Delete"),
        ]
    } else {
        vec![
            tool("key.generate", "Generate key"),
            tool("key.import", "Import"),
            tool("key.copy", "Copy public key"),
            tool("key.export", "Export public key"),
            tool("key.delete", "Delete"),
        ]
    }
}

fn table(ui: &mut Ui, parent: Id<Container>, columns: Vec<Column>) -> Id<Tbl> {
    ui.add(
        parent,
        Table::new(columns, TextRows::default()),
        Layout::default().grow(1.0),
    )
}

impl KeysPage {
    pub fn build(ui: &mut Ui, page: Id<Container>) -> KeysPage {
        let toolbar = ui.add(page, Toolbar::new(tab_tools(0)), Layout::default());
        let tabs = ui.add(
            page,
            Tabs::new(["SSH keys", "OpenPGP keys", "Vault"]),
            Layout::default(),
        );
        let note = ui.add(
            page,
            Label::new("").tone(Tone::Muted).wrap(true),
            Layout::default(),
        );
        let column = || {
            Layout::column()
                .gap(Space::Sm)
                .align(Align::Stretch)
                .grow(1.0)
        };
        let ssh_box = ui.add(page, Container::new(), column());
        let gpg_box = ui.add(page, Container::new(), column());
        let ssh = table(
            ui,
            ssh_box,
            vec![
                Column::new("Name").chars(16.0),
                Column::new("Type").chars(10.0),
                Column::new("Bits").chars(6.0),
                Column::new("Fingerprint").width(ColumnWidth::Fr(1.0)),
                Column::new("Comment").chars(22.0),
                Column::new("State").chars(16.0),
            ],
        );
        let gpg = table(
            ui,
            gpg_box,
            vec![
                Column::new("Key ID").chars(18.0),
                Column::new("Name").width(ColumnWidth::Fr(1.0)),
                Column::new("Type").chars(16.0),
                Column::new("Created").chars(14.0),
                Column::new("Expires").chars(14.0),
                Column::new("Trust").chars(10.0),
                Column::new("Private key").chars(12.0),
            ],
        );
        let vault = VaultTab::build(ui, page);
        let info = ui.add(
            page,
            Label::new("").tone(Tone::Muted).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(gpg_box, true);
        KeysPage {
            tabs,
            toolbar,
            note,
            ssh_box,
            gpg_box,
            ssh,
            gpg,
            vault,
            info,
            ssh_keys: Vec::new(),
            gpg_keys: Vec::new(),
            loaded: [false; 2],
            tab: 0,
        }
    }
}

fn ssh_state(k: &SshKey) -> &'static str {
    if !k.has_private {
        "Public key only"
    } else if k.in_agent {
        "In agent"
    } else if k.encrypted {
        "Passphrase protected"
    } else {
        "No passphrase"
    }
}

fn expires(e: Option<i64>) -> String {
    e.map_or_else(|| "Never".to_string(), rot_core::fmt::date)
}

impl Secrets {
    pub(crate) fn job(&mut self, ui: &mut Ui, f: impl FnOnce() -> Work + Send + 'static) {
        let started = self.waker.as_ref().map(|w| w.spawn_job("secrets-keys", f));
        if let Some(Err(e)) = started {
            self.problem(ui, format!("Cannot start a worker thread: {e}"));
        }
    }

    pub(crate) fn keys_shown(&mut self, ui: &mut Ui) {
        let tab = self.keys.tab;
        self.keys_tab(ui, tab);
    }

    pub(crate) fn keys_reload(&mut self, ui: &mut Ui) {
        self.keys.loaded = [false; 2];
        if self.page == Page::Keys {
            self.keys_shown(ui);
        }
    }

    fn keys_tab(&mut self, ui: &mut Ui, tab: usize) {
        self.keys.tab = tab;
        ui.update(self.keys.tabs, |t| t.set_value(tab));
        ui.set_hidden(self.keys.ssh_box, tab != 0);
        ui.set_hidden(self.keys.gpg_box, tab != 1);
        ui.set_hidden(self.keys.vault.root(), tab != 2);
        ui.update(self.keys.toolbar, |t| t.set_items(tab_tools(tab)));
        let table = match tab {
            0 => self.keys.ssh,
            1 => self.keys.gpg,
            _ => self.keys.vault.table(),
        };
        ui.set_focus(Some(table.id()));
        self.key_info(ui);
        if tab == 2 {
            self.keys_vault_request(ui);
            return;
        }
        if self.waker.is_none() || self.keys.loaded.get(tab).copied().unwrap_or(true) {
            return;
        }
        if let Some(l) = self.keys.loaded.get_mut(tab) {
            *l = true;
        }
        if tab == 0 {
            self.job(ui, || Work::Ssh(backend::list_ssh()));
        } else {
            self.job(ui, || Work::Gpg(backend::list_gpg()));
        }
    }

    fn selected_ssh(&self, ui: &Ui) -> Option<SshKey> {
        let k = ui.get(self.keys.ssh)?.cursor_key()?;
        self.keys
            .ssh_keys
            .iter()
            .find(|x| key_of(&x.name) == k)
            .cloned()
    }

    fn selected_gpg(&self, ui: &Ui) -> Option<GpgKey> {
        let k = ui.get(self.keys.gpg)?.cursor_key()?;
        self.keys
            .gpg_keys
            .iter()
            .find(|x| key_of(&x.fingerprint) == k)
            .cloned()
    }

    fn key_info(&mut self, ui: &mut Ui) {
        let text = if self.keys.tab == 2 {
            self.keys_vault_info(ui)
        } else if self.keys.tab == 0 {
            self.selected_ssh(ui).map_or_else(String::new, |k| {
                format!("{}  {}", k.fingerprint, k.private.display())
            })
        } else {
            self.selected_gpg(ui).map_or_else(String::new, |k| {
                format!("{}  {}", k.fingerprint, k.uids.join("; "))
            })
        };
        ui.update(self.keys.info, |l| l.set_text(text));
    }

    fn fill_ssh(&mut self, ui: &mut Ui, state: SshState) {
        let rows = TextRows::keyed(self.keys_rows_ssh(&state));
        self.keys.ssh_keys = state.keys;
        set_rows(ui, self.keys.ssh, rows);
        let note = if state.agent {
            ""
        } else {
            "No SSH agent is running, so keys cannot be added to it."
        };
        ui.update(self.keys.note, |l| l.set_text(note));
        self.key_info(ui);
    }

    fn keys_rows_ssh(&self, state: &SshState) -> Vec<(String, Vec<String>)> {
        state
            .keys
            .iter()
            .map(|k| {
                (
                    k.name.clone(),
                    vec![
                        k.name.clone(),
                        k.kind.clone(),
                        k.bits.clone(),
                        k.fingerprint.clone(),
                        k.comment.clone(),
                        ssh_state(k).to_string(),
                    ],
                )
            })
            .collect()
    }

    fn fill_gpg(&mut self, ui: &mut Ui, found: Vec<GpgKey>) {
        let rows = TextRows::keyed(found.iter().map(|k| {
            (
                k.fingerprint.clone(),
                vec![
                    k.key_id.clone(),
                    k.uid.clone(),
                    k.algorithm.clone(),
                    rot_core::fmt::date(k.created),
                    expires(k.expires),
                    k.trust.to_string(),
                    if k.secret { "Yes" } else { "Public only" }.to_string(),
                ],
            )
        }));
        self.keys.gpg_keys = found;
        set_rows(ui, self.keys.gpg, rows);
        self.key_info(ui);
    }

    pub(crate) fn work(&mut self, ui: &mut Ui, w: Work) {
        match w {
            Work::Ssh(Ok(s)) => self.fill_ssh(ui, s),
            Work::Gpg(Ok(k)) => self.fill_gpg(ui, k),
            Work::Ssh(Err(e)) | Work::Gpg(Err(e)) | Work::Failed(e) => self.problem(ui, e),
            Work::Done(note, reload) => {
                self.say(ui, note);
                let tab = match reload {
                    Reload::Ssh => 0,
                    Reload::Gpg => 1,
                };
                if let Some(l) = self.keys.loaded.get_mut(tab) {
                    *l = false;
                }
                if self.keys.tab == tab {
                    self.keys_shown(ui);
                }
            }
            Work::Public(Ok(bytes)) => {
                let text = String::from_utf8_lossy(&bytes).trim().to_string();
                self.copy_plain(ui, text, "the public key");
            }
            Work::Public(Err(e)) => self.problem(ui, e),
        }
    }

    pub(crate) fn keys_command(&mut self, ui: &mut Ui, c: Command) {
        if self.page != Page::Keys {
            self.goto(ui, Page::Keys);
        }
        if self.keys.tab == 2 {
            match c {
                Command::KeyAgent => self.keys_vault_load(ui),
                Command::KeyAgentRemove => self.keys_vault_unload(ui),
                _ => self.say(ui, "That does not apply to the keys in the vault."),
            }
            return;
        }
        let ssh = self.keys.tab == 0;
        match c {
            Command::KeyGenerate => {
                if ssh {
                    let comment = String::new();
                    self.open(
                        ui,
                        dialogs::ssh_generate(&self.config, &comment),
                        Pending::SshGenerate,
                    );
                } else {
                    self.open(
                        ui,
                        dialogs::gpg_generate(&self.config),
                        Pending::GpgGenerate,
                    );
                }
            }
            Command::KeyImport => {
                if ssh {
                    let d = FileDialog::open()
                        .title("Import an SSH key")
                        .filter("All files", &["*"]);
                    let id = ui.open_file_dialog(d);
                    self.tag(id, Pending::SshImport);
                } else {
                    let d = FileDialog::open()
                        .title("Import OpenPGP keys")
                        .filter("Key files", &["*.asc", "*.gpg", "*.pgp", "*.key"])
                        .filter("All files", &["*"]);
                    let id = ui.open_file_dialog(d);
                    self.tag(id, Pending::GpgImport);
                }
            }
            Command::KeyCopy => self.copy_public(ui),
            Command::KeyExport => {
                if ssh {
                    self.say(ui, "Use Copy public key for an SSH key.");
                } else if let Some(k) = self.selected_gpg(ui) {
                    let d =
                        FileDialog::save(format!("{}.asc", k.key_id)).title("Export public key");
                    let id = ui.open_file_dialog(d);
                    self.tag(id, Pending::GpgExport(k.fingerprint));
                } else {
                    self.say(ui, "Select a key first.");
                }
            }
            Command::KeyAgent => self.agent_add(ui),
            Command::KeyAgentRemove => match self.selected_ssh(ui) {
                Some(k) if k.has_private => {
                    self.job(ui, move || match backend::agent_remove(&k.private) {
                        Ok(()) => {
                            Work::Done(format!("Removed {} from the agent.", k.name), Reload::Ssh)
                        }
                        Err(e) => Work::Failed(e),
                    })
                }
                _ => self.say(ui, "Select an SSH key with a private key first."),
            },
            Command::KeyDelete => self.delete_key(ui),
            _ => {}
        }
    }

    fn copy_public(&mut self, ui: &mut Ui) {
        if self.keys.tab == 0 {
            match self.selected_ssh(ui) {
                Some(k) => self.job(ui, move || {
                    Work::Public(backend::read_public(&k).map(String::into_bytes))
                }),
                None => self.say(ui, "Select a key first."),
            }
        } else {
            match self.selected_gpg(ui) {
                Some(k) => self.job(ui, move || {
                    Work::Public(backend::export_gpg(&k.fingerprint))
                }),
                None => self.say(ui, "Select a key first."),
            }
        }
    }

    fn agent_add(&mut self, ui: &mut Ui) {
        let Some(k) = self.selected_ssh(ui).filter(|k| k.has_private) else {
            self.say(ui, "Select an SSH key with a private key first.");
            return;
        };
        if k.in_agent {
            self.say(ui, "The key is already in the agent.");
        } else if k.encrypted {
            let spec = dialogs::passphrase(
                "Add key to agent",
                &format!("Enter the passphrase of {}.", k.name),
                false,
                "Add",
            );
            self.open(ui, spec, Pending::SshAgent(k.private));
        } else {
            self.add_to_agent(ui, k.private, Secret::default());
        }
    }

    fn add_to_agent(&mut self, ui: &mut Ui, private: PathBuf, passphrase: Secret) {
        let seconds = self.config.ssh.agent_seconds;
        self.job(ui, move || {
            match backend::agent_add(&private, &passphrase, seconds) {
                Ok(()) => Work::Done("Added the key to the agent.".into(), Reload::Ssh),
                Err(e) => Work::Failed(e),
            }
        });
    }

    fn delete_key(&mut self, ui: &mut Ui) {
        if self.keys.tab == 0 {
            let Some(k) = self.selected_ssh(ui) else {
                self.say(ui, "Select a key first.");
                return;
            };
            let m = MessageDialog::confirm(
                "Delete SSH key",
                format!(
                    "Delete the key {} and its public key? This cannot be undone.",
                    k.name
                ),
                "Delete key",
            )
            .destructive()
            .change(k.private.display().to_string());
            self.open(ui, m.spec(), Pending::DeleteSsh(k.private));
        } else {
            let Some(k) = self.selected_gpg(ui) else {
                self.say(ui, "Select a key first.");
                return;
            };
            let mut m = MessageDialog::confirm(
                "Delete OpenPGP key",
                format!(
                    "Delete {}{}? This cannot be undone.",
                    k.uid,
                    if k.secret { " and its private key" } else { "" }
                ),
                "Delete key",
            )
            .destructive()
            .change(k.fingerprint.clone());
            if k.secret {
                m = m.change("The private key cannot be recovered without a backup.");
            }
            self.open(ui, m.spec(), Pending::DeleteGpg(k.fingerprint));
        }
    }

    pub(crate) fn keys_dialog(&mut self, ui: &mut Ui, p: Pending, mut r: DialogResult) {
        match p {
            Pending::SshGenerate if r.is(dialogs::OK) => self.generate_ssh(ui, &mut r),
            Pending::GpgGenerate if r.is(dialogs::OK) => self.generate_gpg(ui, &mut r),
            Pending::SshAgent(path) if r.is(dialogs::OK) => {
                let pass = Secret::new(r.take_text(dialogs::SECRET).unwrap_or_default());
                self.add_to_agent(ui, path, pass);
            }
            Pending::SshImport if r.is(FILE_OK) => {
                if let Some(file) = r.paths().into_iter().next() {
                    self.job(ui, move || match backend::import_ssh(&file) {
                        Ok(name) => {
                            Work::Done(format!("Imported {name} into ~/.ssh."), Reload::Ssh)
                        }
                        Err(e) => Work::Failed(e),
                    });
                }
            }
            Pending::GpgImport if r.is(FILE_OK) => {
                if let Some(file) = r.paths().into_iter().next() {
                    self.job(ui, move || match backend::import_gpg(&file) {
                        Ok(s) => Work::Done(format!("Imported: {s}"), Reload::Gpg),
                        Err(e) => Work::Failed(e),
                    });
                }
            }
            Pending::GpgExport(fingerprint) if r.is(FILE_OK) => {
                if let Some(file) = r.paths().into_iter().next() {
                    self.job(ui, move || {
                        let saved = backend::export_gpg(&fingerprint).and_then(|b| {
                            rot_sys::fsutil::atomic_write(&file, &b, 0o644)
                                .map_err(|e| format!("{e:#}"))
                        });
                        match saved {
                            Ok(()) => {
                                Work::Done(format!("Exported to {}.", file.display()), Reload::Gpg)
                            }
                            Err(e) => Work::Failed(e),
                        }
                    });
                }
            }
            Pending::DeleteSsh(private) if r.is(MESSAGE_CONFIRM) => {
                if let Some(k) = self
                    .keys
                    .ssh_keys
                    .iter()
                    .find(|k| k.private == private)
                    .cloned()
                {
                    self.job(ui, move || match backend::delete_ssh(&k) {
                        Ok(()) => Work::Done(format!("Deleted {}.", k.name), Reload::Ssh),
                        Err(e) => Work::Failed(e),
                    });
                }
            }
            Pending::DeleteGpg(fingerprint) if r.is(MESSAGE_CONFIRM) => {
                if let Some(k) = self
                    .keys
                    .gpg_keys
                    .iter()
                    .find(|k| k.fingerprint == fingerprint)
                    .cloned()
                {
                    self.job(ui, move || match backend::delete_gpg(&k) {
                        Ok(()) => Work::Done("Deleted the key.".into(), Reload::Gpg),
                        Err(e) => Work::Failed(e),
                    });
                }
            }
            _ => {}
        }
    }

    fn matching_passphrase(&mut self, ui: &mut Ui, r: &mut DialogResult) -> Option<Secret> {
        let pass = Secret::new(r.take_text(dialogs::SECRET).unwrap_or_default());
        let again = Secret::new(r.take_text(dialogs::CONFIRM).unwrap_or_default());
        if pass == again {
            Some(pass)
        } else {
            self.problem(ui, "The passphrases do not match.");
            None
        }
    }

    fn generate_ssh(&mut self, ui: &mut Ui, r: &mut DialogResult) {
        let Some(passphrase) = self.matching_passphrase(ui, r) else {
            return;
        };
        let kind = r
            .index(dialogs::KIND)
            .and_then(|i| dialogs::SSH_KINDS.get(i))
            .copied()
            .unwrap_or("ed25519")
            .to_string();
        let agent = r.bool(dialogs::AGENT) == Some(true);
        let params = SshParams {
            name: r.text(dialogs::NAME).unwrap_or_default().trim().to_string(),
            comment: r
                .text(dialogs::COMMENT)
                .unwrap_or_default()
                .trim()
                .to_string(),
            kind,
            bits: r.number(dialogs::BITS).map_or(0, |b| b as u32),
            passphrase,
            agent_seconds: agent.then_some(self.config.ssh.agent_seconds),
        };
        self.say(ui, "Generating the key.");
        self.job(ui, move || match backend::generate_ssh(params) {
            Ok(p) => Work::Done(format!("Generated {}.", p.display()), Reload::Ssh),
            Err(e) => Work::Failed(e),
        });
    }

    fn generate_gpg(&mut self, ui: &mut Ui, r: &mut DialogResult) {
        let Some(passphrase) = self.matching_passphrase(ui, r) else {
            return;
        };
        let algorithm = r
            .index(dialogs::KIND)
            .and_then(|i| dialogs::GPG_ALGORITHMS.get(i))
            .map_or("ed25519", |(id, _)| *id)
            .to_string();
        let params = GpgParams {
            name: r.text(dialogs::NAME).unwrap_or_default().to_string(),
            email: r.text(dialogs::EMAIL).unwrap_or_default().to_string(),
            comment: r.text(dialogs::COMMENT).unwrap_or_default().to_string(),
            algorithm,
            expires: if r.bool(dialogs::NEVER).unwrap_or(false) {
                "never".to_string()
            } else {
                r.text(dialogs::EXPIRES).unwrap_or_default().to_string()
            },
            passphrase,
        };
        self.say(ui, "Generating the key. This can take a moment.");
        self.job(ui, move || match backend::generate_gpg(params) {
            Ok(_) => Work::Done("Generated the key.".into(), Reload::Gpg),
            Err(e) => Work::Failed(e),
        });
    }

    pub(crate) fn keys_event(&mut self, ui: &mut Ui, e: Event) {
        match e {
            Event::SelectionChanged(w, i) if w == self.keys.tabs.id() => self.keys_tab(ui, i),
            Event::RowSelected(w, _)
                if w == self.keys.ssh.id()
                    || w == self.keys.gpg.id()
                    || w == self.keys.vault.table().id() =>
            {
                self.key_info(ui);
            }
            Event::RowActivated(w, _) if w == self.keys.ssh.id() || w == self.keys.gpg.id() => {
                self.copy_public(ui);
            }
            _ => {}
        }
    }
}
