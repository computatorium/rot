use rot_ui::StatusReport;
use std::collections::HashSet;

use rot_ui::{Align, Column, ColumnWidth, Container, Id, Label, Layout, Space, Table, Tone, Ui};
use rot_vault::paths;
use rot_vault::sshagent::SshEntry;

use crate::app::Secrets;
use crate::app::keyring::Tbl;
use crate::app::keyring::model::{TextRows, key_of, set_rows};
use crate::app::vault_page::Phase;
use crate::app::worker::{Req, SshView};

const LOCKED: &str = "Unlock the vault to see its SSH keys.";
const EMPTY: &str = "No item in this vault holds an SSH key set up for the agent.";

pub struct VaultTab {
    root: Id<Container>,
    table: Id<Tbl>,
    note: Id<Label>,
    entries: Vec<SshEntry>,
    loaded: HashSet<String>,
}

impl VaultTab {
    pub fn build(ui: &mut Ui, page: Id<Container>) -> VaultTab {
        let root = ui.add(
            page,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .align(Align::Stretch)
                .grow(1.0),
        );
        let table = ui.add(
            root,
            Table::new(
                vec![
                    Column::new("Item").width(ColumnWidth::Fr(1.0)),
                    Column::new("Fingerprint").chars(48.0),
                    Column::new("Agent").chars(18.0),
                    Column::new("Automatic").chars(26.0),
                ],
                TextRows::default(),
            ),
            Layout::default().grow(1.0),
        );
        let note = ui.add(
            root,
            Label::new(LOCKED).tone(Tone::Muted).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(root, true);
        VaultTab {
            root,
            table,
            note,
            entries: Vec::new(),
            loaded: HashSet::new(),
        }
    }

    pub fn root(&self) -> Id<Container> {
        self.root
    }

    pub fn table(&self) -> Id<Tbl> {
        self.table
    }

    fn in_agent(&self, e: &SshEntry) -> bool {
        e.fingerprint
            .as_ref()
            .is_some_and(|f| self.loaded.contains(f))
    }

    fn agent_state(&self, e: &SshEntry) -> &'static str {
        if !e.settings.allow_use {
            "Not allowed"
        } else if self.in_agent(e) {
            "In agent"
        } else {
            "Not loaded"
        }
    }
}

fn automatic(e: &SshEntry) -> &'static str {
    match (e.settings.add_at_open, e.settings.remove_at_close) {
        (true, true) => "Loads at unlock, unloads at lock",
        (true, false) => "Loads at unlock",
        (false, true) => "Unloads at lock",
        (false, false) => "",
    }
}

impl Secrets {
    pub(crate) fn keys_vault_request(&mut self, ui: &mut Ui) {
        if self.vault.phase == Phase::Open {
            self.vault_send(ui, Req::SshList);
        } else {
            self.keys_vault_clear(ui);
        }
    }

    pub(crate) fn keys_vault_clear(&mut self, ui: &mut Ui) {
        let tab = &mut self.keys.vault;
        tab.entries.clear();
        tab.loaded.clear();
        let (table, note) = (tab.table, tab.note);
        set_rows(ui, table, TextRows::default());
        ui.update(note, |l| l.set_text(LOCKED));
    }

    pub(crate) fn keys_vault_loaded(&mut self, ui: &mut Ui, view: SshView) {
        let tab = &mut self.keys.vault;
        tab.entries = view.entries;
        tab.loaded = view.loaded;
        let rows = TextRows::keyed(tab.entries.iter().map(|e| {
            (
                paths::id_hex(e.id),
                vec![
                    e.path.clone(),
                    e.fingerprint.clone().unwrap_or_default(),
                    tab.agent_state(e).to_string(),
                    automatic(e).to_string(),
                ],
            )
        }));
        let note = match (&view.agent_error, tab.entries.is_empty()) {
            (Some(e), _) => format!("The SSH agent cannot be reached. {e}"),
            (None, true) => EMPTY.to_string(),
            (None, false) => String::new(),
        };
        let (table, note_id) = (tab.table, tab.note);
        set_rows(ui, table, rows);
        ui.update(note_id, |l| l.set_text(note));
    }

    pub(crate) fn keys_vault_selected(&self, ui: &Ui) -> Option<&SshEntry> {
        let key = ui.get(self.keys.vault.table)?.cursor_key()?;
        self.keys
            .vault
            .entries
            .iter()
            .find(|e| key_of(&paths::id_hex(e.id)) == key)
    }

    pub(crate) fn keys_vault_info(&self, ui: &Ui) -> String {
        self.keys_vault_selected(ui)
            .map_or_else(String::new, |e| e.path.clone())
    }

    pub(crate) fn keys_vault_load(&mut self, ui: &mut Ui) {
        let Some(id) = self.keys_vault_selected(ui).map(|e| e.id) else {
            self.say(ui, "Select a vault key first.");
            return;
        };
        self.vault_send(ui, Req::SshAdd(id));
    }

    pub(crate) fn keys_vault_unload(&mut self, ui: &mut Ui) {
        let Some(id) = self.keys_vault_selected(ui).map(|e| e.id) else {
            self.say(ui, "Select a vault key first.");
            return;
        };
        self.vault_send(ui, Req::SshRemove(id));
    }
}
