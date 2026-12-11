pub mod model;
pub mod service;

use crate::cmd::Command;
use rot_ui::StatusReport;
use std::collections::BTreeMap;
use std::time::Duration;

use rot_desktop::secrets::{CollectionInfo, ItemUpdate, SCHEMA_ATTRIBUTE, SecretsError};
use rot_sys::secret::Secret;
use rot_ui::{
    Align, Button, Column, ColumnWidth, Container, DialogResult, Direction, Empty, Event, Id,
    Label, Layout, List, ListRow, MESSAGE_CONFIRM, MenuItem, MessageDialog, SearchField, SortDir,
    Space, SplitPane, Table, TextArea, TextInput, Tone, ToolItem, Toolbar, Ui, WidgetId,
};
use rot_vault::generate;

use self::model::{
    Entry, GENERIC_SCHEMA, NOTES, TextRows, URL, USERNAME, key_of, set_rows, sort_entries,
};
use self::service::{NewItem, Op, Req, Service, Snapshot};
use super::{Fill, Local, Pending, Secrets};
use crate::dialogs;
use crate::gen_dialog;

pub type Tbl = Table<TextRows>;

const QUIT_GRACE: Duration = Duration::from_secs(4);
const NO_PROVIDER: &str = "No Secret Service provider is running. Turn on Serve passwords to apps in the Secrets preferences and log in again.";

struct Detail {
    label: Id<TextInput>,
    secret: Id<TextInput>,
    copy: Id<Button>,
    generate: Id<Button>,
    attrs: Id<Tbl>,
    add: Id<Button>,
    remove: Id<Button>,
    info: Id<Label>,
    notes: Id<TextArea>,
    save: Id<Button>,
    revert: Id<Button>,
}

struct Passwords {
    notice: Id<Label>,
    body: Id<Container>,
    toolbar: Id<Toolbar>,
    search: Id<SearchField>,
    rings: Id<List>,
    items: Id<Tbl>,
    detail: Detail,
}

struct Current {
    path: String,
    label: String,
    attributes: BTreeMap<String, String>,
    modified: i64,
    rows: Vec<(String, String)>,
    readable: bool,
    dirty: bool,
    secret_dirty: bool,
}

pub struct Keyring {
    service: Option<Service>,
    pw: Passwords,
    collections: Vec<CollectionInfo>,
    entries: Vec<Entry>,
    shown: Vec<Entry>,
    ring: Option<String>,
    sort: (usize, SortDir),
    current: Option<Current>,
    no_provider: bool,
    refreshing: bool,
    stale: bool,
    pending_select: Option<String>,
    reveal_token: u64,
    revealed: bool,
    quitting: bool,
}

fn row_layout() -> Layout {
    Layout::row().gap(Space::Sm).align(Align::Center)
}

fn column_layout() -> Layout {
    Layout::column().gap(Space::Sm).align(Align::Stretch)
}

fn tool(command: &str, label: &str) -> ToolItem {
    ToolItem::new(command, label)
}

fn attr_rows(rows: &[(String, String)]) -> TextRows {
    TextRows::keyed(
        rows.iter()
            .enumerate()
            .map(|(i, (k, v))| (i.to_string(), vec![k.clone(), v.clone()])),
    )
}

impl Keyring {
    pub fn build(ui: &mut Ui, parent: Id<Container>) -> Keyring {
        let m = ui.theme().metrics;
        let page = parent;
        let notice = ui.add(page, Label::new("").wrap(true), Layout::default());
        let body = ui.add(page, Container::new(), column_layout().grow(1.0));
        let bar = ui.add(body, Container::new(), row_layout());
        let toolbar = ui.add(
            bar,
            Toolbar::new(vec![
                tool("keyring.new_item", "New item"),
                tool("keyring.new", "New keyring"),
                tool("copy_secret", "Copy secret"),
                tool("copy_username", "Copy username"),
                tool("delete", "Delete"),
                ToolItem::separator(),
                tool("keyring.lock", "Lock or unlock"),
                tool("lock_all", "Lock all"),
                tool("generate", "Generator"),
            ]),
            Layout::default().grow(1.0),
        );
        let search = ui.add(
            bar,
            SearchField::new().placeholder("Search items..."),
            Layout::default().width(m.search_w),
        );
        let outer = ui.add(body, SplitPane::side(&m), Layout::default().grow(1.0));
        let rings = ui.add(
            outer,
            List::new(vec![ListRow::new("All items")]).visible_rows(6),
            Layout::default(),
        );
        let inner = ui.add(
            outer,
            SplitPane::new(Direction::Row)
                .position(m.dialog_normal)
                .min(m.pane_min_w, m.pane_min_w),
            Layout::default(),
        );
        let menu = rot_ui::Menu::new(vec![
            MenuItem::new("Copy &secret", Command::CopySecret),
            MenuItem::new("Copy &username", Command::CopyUsername),
            MenuItem::separator(),
            MenuItem::new("&Delete", Command::Delete),
        ]);
        let items = ui.add(
            inner,
            Table::new(
                vec![
                    Column::new("Label")
                        .width(ColumnWidth::Fr(1.0))
                        .sortable(true),
                    Column::new("Username").chars(16.0).sortable(true),
                    Column::new("Kind").chars(14.0).sortable(true),
                    Column::new("Keyring")
                        .chars(12.0)
                        .sortable(true)
                        .visible(true),
                    Column::new("Modified").chars(18.0).sortable(true),
                ],
                TextRows::default(),
            )
            .multi(true)
            .with_sort(0, SortDir::Asc)
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        let detail = Keyring::build_detail(ui, inner);
        Keyring {
            service: None,
            pw: Passwords {
                notice,
                body,
                toolbar,
                search,
                rings,
                items,
                detail,
            },
            collections: Vec::new(),
            entries: Vec::new(),
            shown: Vec::new(),
            ring: None,
            sort: (0, SortDir::Asc),
            current: None,
            no_provider: false,
            refreshing: false,
            stale: false,
            pending_select: None,
            reveal_token: 0,
            revealed: false,
            quitting: false,
        }
    }

    fn build_detail(ui: &mut Ui, parent: Id<SplitPane>) -> Detail {
        let root = ui.add(parent, Container::new(), column_layout().pad(Space::Sm));
        ui.add(root, Label::new("Label"), Layout::default());
        let label = ui.add(root, TextInput::new(), Layout::default());
        ui.add(root, Label::new("Secret"), Layout::default());
        let secret = ui.add(root, TextInput::password(), Layout::default());
        let tools = ui.add(root, Container::new(), row_layout());
        let copy = ui.add(tools, Button::new("Copy secret"), Layout::default());
        let generate = ui.add(tools, Button::new("Generate"), Layout::default());
        ui.add(root, Label::new("Attributes"), Layout::default());
        let attrs = ui.add(
            root,
            Table::new(
                vec![
                    Column::new("Name").chars(14.0).editable(true, false),
                    Column::new("Value")
                        .width(ColumnWidth::Fr(1.0))
                        .editable(true, false),
                ],
                TextRows::default(),
            )
            .visible_rows(5),
            Layout::default(),
        );
        let attr_tools = ui.add(root, Container::new(), row_layout());
        let add = ui.add(attr_tools, Button::new("Add attribute"), Layout::default());
        let remove = ui.add(attr_tools, Button::new("Remove"), Layout::default());
        ui.add(root, Label::new("Notes"), Layout::default());
        let notes = ui.add(
            root,
            TextArea::new().wrap(true).label("Notes"),
            Layout::default().grow(1.0),
        );
        let info = ui.add(root, Label::new("").tone(Tone::Muted), Layout::default());
        let actions = ui.add(root, Container::new(), row_layout());
        let save = ui.add(actions, Button::new("Save"), Layout::default());
        let revert = ui.add(actions, Button::new("Revert"), Layout::default());
        Detail {
            label,
            secret,
            copy,
            generate,
            attrs,
            add,
            remove,
            info,
            notes,
            save,
            revert,
        }
    }

    pub fn search_id(&self) -> WidgetId {
        self.pw.search.id()
    }

    pub fn items_id(&self) -> WidgetId {
        self.pw.items.id()
    }

    pub fn owns(&self, w: WidgetId) -> bool {
        let d = &self.pw.detail;
        [
            self.pw.search.id(),
            self.pw.rings.id(),
            self.pw.items.id(),
            d.label.id(),
            d.secret.id(),
            d.copy.id(),
            d.generate.id(),
            d.attrs.id(),
            d.add.id(),
            d.remove.id(),
            d.notes.id(),
            d.save.id(),
            d.revert.id(),
        ]
        .contains(&w)
    }
}

impl Secrets {
    pub(crate) fn kr_start(&mut self, ui: &mut Ui) {
        let Some(waker) = self.waker.clone() else {
            return;
        };
        match Service::start(waker) {
            Ok(s) => {
                self.kr.service = Some(s);
                self.kr_refresh(ui);
            }
            Err(e) => self.problem(ui, e),
        }
    }

    pub(crate) fn kr_send(&mut self, ui: &mut Ui, req: Req) {
        let ok = self.kr.service.as_ref().is_some_and(|s| s.send(req));
        if !ok {
            self.problem(ui, "The Secret Service worker is not running.");
        }
    }

    pub(crate) fn kr_refresh(&mut self, ui: &mut Ui) {
        if self.kr.refreshing {
            self.kr.stale = true;
            return;
        }
        self.kr.refreshing = true;
        self.kr_send(ui, Req::Refresh);
    }

    fn kr_error(&mut self, ui: &mut Ui, what: &str, e: &SecretsError) {
        match e {
            SecretsError::NoProvider => self.kr_set_no_provider(ui, true),
            SecretsError::Dismissed => self.say(ui, format!("{what} cancelled.")),
            other => self.problem(ui, format!("{what} failed: {other}")),
        }
    }

    fn kr_set_no_provider(&mut self, ui: &mut Ui, on: bool) {
        self.kr.no_provider = on;
        let text = if on { NO_PROVIDER } else { "" };
        ui.update(self.kr.pw.notice, |l| l.set_text(text));
        ui.set_hidden(self.kr.pw.notice, !on);
        ui.set_hidden(self.kr.pw.body, on);
        self.kr_sync_actions(ui);
    }

    fn kr_ring_info(&self) -> Option<&CollectionInfo> {
        let p = self.kr.ring.as_deref()?;
        self.kr.collections.iter().find(|c| c.path == p)
    }

    fn kr_unlocked(&self) -> Vec<&CollectionInfo> {
        self.kr.collections.iter().filter(|c| !c.locked).collect()
    }

    fn kr_apply_snapshot(&mut self, ui: &mut Ui, snap: Snapshot) {
        self.kr_set_no_provider(ui, false);
        self.kr.collections = snap.collections;
        let mut entries = Vec::new();
        for (path, items) in snap.items {
            let label = self
                .kr
                .collections
                .iter()
                .find(|c| c.path == path)
                .map(|c| c.label.clone())
                .unwrap_or_default();
            for info in items {
                entries.push(Entry::new(info, &path, &label));
            }
        }
        self.kr.entries = entries;
        if self
            .kr
            .ring
            .as_ref()
            .is_some_and(|r| !self.kr.collections.iter().any(|c| &c.path == r))
        {
            self.kr.ring = None;
        }
        self.kr_rebuild_rings(ui);
        self.kr_rebuild_items(ui);
        match self.kr.pending_select.take() {
            Some(p) if self.kr.shown.iter().any(|e| e.path == p) => self.kr_select_path(ui, &p),
            other => {
                self.kr.pending_select = other;
                self.kr_reconcile_current(ui);
            }
        }
        self.kr_sync_actions(ui);
    }

    fn kr_rebuild_rings(&mut self, ui: &mut Ui) {
        let mut rows = vec![ListRow::new("All items").detail(rot_core::fmt::count(
            self.kr.entries.len(),
            "item",
            "items",
        ))];
        for c in &self.kr.collections {
            let mut detail = if c.locked {
                "Locked".to_string()
            } else {
                rot_core::fmt::count(c.items, "item", "items")
            };
            if c.default {
                detail.push_str(", default");
            }
            rows.push(ListRow::new(c.label.clone()).detail(detail));
        }
        let selected = self
            .kr
            .ring
            .as_ref()
            .and_then(|r| self.kr.collections.iter().position(|c| &c.path == r))
            .map_or(0, |i| i + 1);
        ui.update(self.kr.pw.rings, |l| {
            l.set_rows(rows);
            l.set_value(Some(selected))
        });
    }

    fn kr_rebuild_items(&mut self, ui: &mut Ui) {
        let needle = ui
            .get(self.kr.pw.search)
            .map(|s| s.value().to_string())
            .unwrap_or_default();
        let pool: Vec<&Entry> = self
            .kr
            .entries
            .iter()
            .filter(|e| self.kr.ring.as_ref().is_none_or(|r| &e.collection == r))
            .collect();
        let mut finder = rot_ui::Finder::new();
        for e in &pool {
            finder.add([
                (rot_ui::Field::Title, e.label.as_str()),
                (rot_ui::Field::Keywords, e.keyring.as_str()),
                (rot_ui::Field::Keywords, e.kind.as_str()),
                (rot_ui::Field::Description, e.keywords().as_str()),
            ]);
        }
        let mut shown: Vec<Entry> = finder
            .run(&needle)
            .into_iter()
            .filter_map(|f| pool.get(f.item).map(|e| (*e).clone()))
            .collect();
        sort_entries(&mut shown, self.kr.sort.0, self.kr.sort.1);
        let rows = TextRows::keyed(shown.iter().map(|e| (e.path.clone(), e.cells())));
        self.kr.shown = shown;
        let all = self.kr.ring.is_none();
        let keep: Vec<u64> = self.kr.current.iter().map(|c| key_of(&c.path)).collect();
        ui.update(self.kr.pw.items, |t| {
            t.update(|m| *m = rows);
            t.set_column_visible(3, all);
            t.select_keys(&keep)
        });
        let note = match self.kr_ring_info() {
            Some(c) if c.locked => {
                Empty::new("This keyring is locked.").hint("Press Enter on it to unlock.")
            }
            _ if self.kr.entries.is_empty() => {
                Empty::new("No items yet.").hint("Use File, New keyring item to add one.")
            }
            _ => Empty::new("Nothing matches."),
        };
        ui.update(self.kr.pw.items, |t| t.set_empty(Some(note)));
    }

    fn kr_reconcile_current(&mut self, ui: &mut Ui) {
        let Some(cur) = &self.kr.current else { return };
        let found = self.kr.entries.iter().find(|e| e.path == cur.path).cloned();
        match found {
            None => {
                self.kr.current = None;
                self.kr_show_current(ui);
            }
            Some(e) => {
                let changed = e.modified != cur.modified;
                if changed && !cur.dirty {
                    self.kr_open_entry(ui, &e);
                }
            }
        }
    }

    fn kr_select_path(&mut self, ui: &mut Ui, path: &str) {
        let key = key_of(path);
        ui.update(self.kr.pw.items, |t| t.select_keys(&[key]));
        if let Some(e) = self.kr.shown.iter().find(|e| e.path == path).cloned() {
            self.kr_open_entry(ui, &e);
        }
    }

    fn kr_open_entry(&mut self, ui: &mut Ui, e: &Entry) {
        self.kr_reveal(ui, false);
        let rows: Vec<(String, String)> = e
            .attributes
            .iter()
            .filter(|(k, _)| k.as_str() != SCHEMA_ATTRIBUTE && k.as_str() != NOTES)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.kr.current = Some(Current {
            path: e.path.clone(),
            label: e.label.clone(),
            attributes: e.attributes.clone(),
            modified: e.modified,
            rows,
            readable: false,
            dirty: false,
            secret_dirty: false,
        });
        ui.update(self.kr.pw.detail.secret, |t| t.set_value(""));
        self.kr_show_current(ui);
        self.kr_send(ui, Req::Secret(e.path.clone()));
    }

    fn kr_show_current(&mut self, ui: &mut Ui) {
        let d = &self.kr.pw.detail;
        let (label, notes, info, rows) = match &self.kr.current {
            Some(c) => (
                c.label.clone(),
                c.attributes.get(NOTES).cloned().unwrap_or_default(),
                format!(
                    "Created {}. Modified {}.",
                    self.kr_created_text(&c.path),
                    rot_core::fmt::datetime(c.modified)
                ),
                attr_rows(&c.rows),
            ),
            None => (
                String::new(),
                String::new(),
                String::new(),
                TextRows::default(),
            ),
        };
        ui.update(d.label, |t| t.set_value(label));
        ui.update(d.notes, |t| t.set_text(&notes));
        ui.update(d.info, |l| l.set_text(info));
        set_rows(ui, d.attrs, rows);
        if self.kr.current.is_none() {
            ui.update(d.secret, |t| t.set_value(""));
        }
        self.kr_sync_actions(ui);
    }

    fn kr_created_text(&self, path: &str) -> String {
        self.kr
            .entries
            .iter()
            .find(|e| e.path == path)
            .map(|e| rot_core::fmt::datetime(e.created))
            .unwrap_or_default()
    }

    fn kr_sync_actions(&mut self, ui: &mut Ui) {
        let d = &self.kr.pw.detail;
        let have = self.kr.current.is_some();
        let readable = self.kr.current.as_ref().is_some_and(|c| c.readable);
        let dirty = self.kr.current.as_ref().is_some_and(|c| c.dirty);
        let any_unlocked = !self.kr_unlocked().is_empty();
        ui.set_disabled(d.label, !have);
        ui.set_disabled(d.secret, !readable);
        ui.set_disabled(d.copy, !readable);
        ui.set_disabled(d.generate, !readable);
        ui.set_disabled(d.attrs, !have);
        ui.set_disabled(d.add, !have);
        ui.set_disabled(d.remove, !have);
        ui.set_disabled(d.notes, !have);
        ui.set_disabled(d.save, !dirty);
        ui.set_disabled(d.revert, !dirty);
        let selected = ui
            .get(self.kr.pw.items)
            .map_or(0, |t| t.selected_keys().len());
        ui.update(self.kr.pw.toolbar, |t| {
            t.set_enabled(Command::KeyringNewItem.name(), any_unlocked);
            t.set_enabled(Command::CopySecret.name(), readable);
            t.set_enabled(Command::CopyUsername.name(), have);
            t.set_enabled(Command::Delete.name(), selected > 0);
            t.set_enabled(Command::LockAll.name(), any_unlocked)
        });
    }

    pub(crate) fn kr_reveal(&mut self, ui: &mut Ui, on: bool) {
        self.kr.revealed = on;
        ui.update(self.kr.pw.detail.secret, |t| t.set_shown(on));
        self.kr.reveal_token += 1;
        let secs = u64::from(self.config.secrets.reveal_seconds);
        if on
            && secs > 0
            && let Some(w) = &self.waker
        {
            w.send_after(
                Duration::from_secs(secs),
                Local::HideKeyring(self.kr.reveal_token),
            );
        }
    }

    pub(crate) fn kr_toggle_reveal(&mut self, ui: &mut Ui) {
        if self.kr.current.as_ref().is_some_and(|c| c.readable) {
            let on = !self.kr.revealed;
            self.kr_reveal(ui, on);
        }
    }

    pub(crate) fn kr_hide(&mut self, ui: &mut Ui, token: u64) {
        if token == self.kr.reveal_token {
            self.kr_reveal(ui, false);
        }
    }

    pub(crate) fn kr_forget(&mut self, ui: &mut Ui) {
        self.kr_reveal(ui, false);
        ui.update(self.kr.pw.detail.secret, |t| t.set_value(""));
        self.kr.current = None;
        self.kr_show_current(ui);
    }

    fn kr_secret_input(&self, ui: &Ui) -> Option<String> {
        ui.get(self.kr.pw.detail.secret)
            .map(|t| t.value().to_string())
    }

    pub(crate) fn kr_copy_secret(&mut self, ui: &mut Ui) {
        if !self.kr.current.as_ref().is_some_and(|c| c.readable) {
            self.say(ui, "Select an unlocked item first.");
            return;
        }
        if let Some(text) = self.kr_secret_input(ui) {
            let text = zeroize::Zeroizing::new(text);
            self.copy_secret_text(ui, &text, "the secret");
        }
    }

    pub(crate) fn kr_copy_username(&mut self, ui: &mut Ui) {
        let name = self
            .kr
            .current
            .as_ref()
            .and_then(|c| self.kr.entries.iter().find(|e| e.path == c.path))
            .map(|e| e.username.clone())
            .filter(|n| !n.is_empty());
        match name {
            Some(n) => self.copy_plain(ui, n, "the username"),
            None => self.say(ui, "This item has no username."),
        }
    }

    fn kr_mark_dirty(&mut self, ui: &mut Ui) {
        if let Some(c) = &mut self.kr.current
            && !c.dirty
        {
            c.dirty = true;
            self.kr_sync_actions(ui);
        }
    }

    fn kr_read_attrs(&self, ui: &Ui) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(c) = &self.kr.current {
            for (k, v) in &c.rows {
                if !k.trim().is_empty() {
                    out.insert(k.trim().to_string(), v.clone());
                }
            }
            if let Some(s) = c.attributes.get(SCHEMA_ATTRIBUTE) {
                out.insert(SCHEMA_ATTRIBUTE.to_string(), s.clone());
            }
        }
        let notes = ui
            .get(self.kr.pw.detail.notes)
            .map(TextArea::text)
            .unwrap_or_default();
        if !notes.is_empty() {
            out.insert(NOTES.to_string(), notes);
        }
        out
    }

    pub(crate) fn kr_save(&mut self, ui: &mut Ui) {
        let Some(c) = &self.kr.current else { return };
        if !c.dirty {
            return;
        }
        let label = ui
            .get(self.kr.pw.detail.label)
            .map(|t| t.value().trim().to_string())
            .unwrap_or_default();
        if label.is_empty() {
            self.problem(ui, "An item needs a label.");
            return;
        }
        let attrs = self.kr_read_attrs(ui);
        let mut u = ItemUpdate::default();
        let Some(c) = &self.kr.current else { return };
        if label != c.label {
            u.label = Some(label);
        }
        if attrs != c.attributes {
            u.attributes = Some(attrs);
        }
        if c.secret_dirty && c.readable {
            u.secret = self.kr_secret_input(ui).map(Secret::new);
        }
        let path = c.path.clone();
        self.kr_send(ui, Req::Update(path, u));
    }

    pub(crate) fn kr_revert(&mut self, ui: &mut Ui) {
        let Some(path) = self.kr.current.as_ref().map(|c| c.path.clone()) else {
            return;
        };
        if let Some(e) = self.kr.entries.iter().find(|e| e.path == path).cloned() {
            self.kr_open_entry(ui, &e);
        }
    }

    pub(crate) fn kr_new_item(&mut self, ui: &mut Ui) {
        let open = self.kr_unlocked();
        if open.is_empty() {
            self.say(ui, "Unlock a keyring first.");
            return;
        }
        let paths: Vec<String> = open.iter().map(|c| c.path.clone()).collect();
        let labels: Vec<String> = open.iter().map(|c| c.label.clone()).collect();
        let preferred = self
            .kr
            .ring
            .clone()
            .filter(|r| paths.contains(r))
            .or_else(|| open.iter().find(|c| c.default).map(|c| c.path.clone()));
        let selected = preferred
            .and_then(|p| paths.iter().position(|x| *x == p))
            .unwrap_or(0);
        let spec = dialogs::new_item(labels, selected, true, false);
        self.open(ui, spec, Pending::NewItem(paths));
    }

    pub(crate) fn kr_new_keyring(&mut self, ui: &mut Ui) {
        let spec = dialogs::prompt(
            "New keyring",
            "Name the new keyring. Your provider asks for its password.",
            "",
            "Create",
        );
        self.open(ui, spec, Pending::NewKeyring);
    }

    pub(crate) fn kr_rename(&mut self, ui: &mut Ui) {
        match self.kr_ring_info().cloned() {
            Some(c) => {
                let spec =
                    dialogs::prompt("Rename keyring", "Enter the new name.", &c.label, "Rename");
                self.open(ui, spec, Pending::Rename(c.path));
            }
            None => self.say(ui, "Select a keyring first."),
        }
    }

    pub(crate) fn kr_make_default(&mut self, ui: &mut Ui) {
        match self.kr_ring_info().map(|c| c.path.clone()) {
            Some(p) => self.kr_send(ui, Req::SetDefault(p)),
            None => self.say(ui, "Select a keyring first."),
        }
    }

    fn kr_selected_entries(&self, ui: &Ui) -> Vec<Entry> {
        let keys = ui
            .get(self.kr.pw.items)
            .map(Tbl::selected_keys)
            .unwrap_or_default();
        self.kr
            .shown
            .iter()
            .filter(|e| keys.contains(&key_of(&e.path)))
            .cloned()
            .collect()
    }

    pub(crate) fn kr_delete(&mut self, ui: &mut Ui) {
        if ui.focused() == Some(self.kr.pw.rings.id()) {
            self.kr_delete_keyring(ui);
            return;
        }
        let picked = self.kr_selected_entries(ui);
        if picked.is_empty() {
            self.say(ui, "Select the items to delete.");
            return;
        }
        let paths: Vec<String> = picked.iter().map(|e| e.path.clone()).collect();
        if !self.config.secrets.confirm_delete {
            self.kr_send(ui, Req::Delete(paths));
            return;
        }
        let mut m = MessageDialog::confirm(
            "Delete items",
            format!(
                "Delete {}? This cannot be undone.",
                rot_core::fmt::count(picked.len(), "item", "items")
            ),
            "Delete",
        )
        .destructive();
        for e in picked.iter().take(8) {
            m = m.change(e.label.clone());
        }
        self.open(ui, m.spec(), Pending::DeleteItems(paths));
    }

    pub(crate) fn kr_delete_keyring(&mut self, ui: &mut Ui) {
        let Some(c) = self.kr_ring_info().cloned() else {
            self.say(ui, "Select a keyring first.");
            return;
        };
        let m = MessageDialog::confirm(
            "Delete keyring",
            format!(
                "Delete the keyring {} and its {}? This cannot be undone.",
                c.label,
                rot_core::fmt::count(c.items, "item", "items")
            ),
            "Delete keyring",
        )
        .destructive();
        self.open(ui, m.spec(), Pending::DeleteKeyring(c.path));
    }

    pub(crate) fn kr_lock_toggle(&mut self, ui: &mut Ui) {
        let targets: Vec<&CollectionInfo> = match self.kr_ring_info() {
            Some(c) => vec![c],
            None => self.kr.collections.iter().collect(),
        };
        let any_unlocked = targets.iter().any(|c| !c.locked);
        let paths: Vec<String> = targets
            .iter()
            .filter(|c| c.locked != any_unlocked)
            .map(|c| c.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        if any_unlocked {
            self.kr_forget(ui);
            self.kr_send(ui, Req::Lock(paths));
        } else {
            self.kr_send(ui, Req::Unlock(paths));
        }
    }

    pub(crate) fn kr_lock_all(&mut self, ui: &mut Ui) {
        let paths: Vec<String> = self.kr_unlocked().iter().map(|c| c.path.clone()).collect();
        self.kr_forget(ui);
        if !paths.is_empty() {
            self.kr_send(ui, Req::Lock(paths));
        }
    }

    pub(crate) fn kr_lock_for_quit(&mut self, ui: &mut Ui) -> bool {
        let paths: Vec<String> = self.kr_unlocked().iter().map(|c| c.path.clone()).collect();
        if paths.is_empty() || self.kr.quitting {
            return false;
        }
        self.kr.quitting = true;
        self.kr_send(ui, Req::Lock(paths));
        if let Some(w) = &self.waker {
            w.send_after(QUIT_GRACE, Local::ForceQuit);
        }
        true
    }

    pub(crate) fn kr_message(&mut self, ui: &mut Ui, m: service::Msg) {
        match m {
            service::Msg::Snapshot(r) => {
                self.kr.refreshing = false;
                match r {
                    Ok(s) => self.kr_apply_snapshot(ui, s),
                    Err(e) => self.kr_error(ui, "Reading the keyrings", &e),
                }
                if std::mem::take(&mut self.kr.stale) {
                    self.kr_refresh(ui);
                }
            }
            service::Msg::Changed => self.kr_refresh(ui),
            service::Msg::Secret(path, r) => self.kr_secret_loaded(ui, &path, r),
            service::Msg::Done(op, r) => self.kr_done(ui, op, r),
        }
    }

    fn kr_secret_loaded(&mut self, ui: &mut Ui, path: &str, r: Result<Secret, SecretsError>) {
        let current = self.kr.current.as_ref().is_some_and(|c| c.path == path);
        if !current {
            return;
        }
        match r {
            Ok(s) => {
                ui.update(self.kr.pw.detail.secret, |t| t.set_value(s.expose()));
                if let Some(c) = &mut self.kr.current {
                    c.readable = true;
                }
            }
            Err(SecretsError::NotText) => {
                self.say(
                    ui,
                    "This secret is not text, so it cannot be shown or edited here.",
                );
            }
            Err(SecretsError::Locked) => self.say(ui, "This keyring is locked."),
            Err(e) => self.kr_error(ui, "Reading the secret", &e),
        }
        self.kr_sync_actions(ui);
    }

    fn kr_done(&mut self, ui: &mut Ui, op: Op, r: Result<service::Done, SecretsError>) {
        let what = match op {
            Op::Unlock => "Unlock",
            Op::Lock => "Lock",
            Op::CreateKeyring => "Creating the keyring",
            Op::DeleteKeyring => "Deleting the keyring",
            Op::Rename => "Renaming the keyring",
            Op::Default => "Setting the default keyring",
            Op::CreateItem => "Creating the item",
            Op::Save => "Saving",
            Op::Delete => "Deleting",
        };
        let done = match r {
            Ok(d) => d,
            Err(e) => {
                self.kr_error(ui, what, &e);
                if op == Op::Lock {
                    self.kr_refresh(ui);
                }
                if self.kr.quitting {
                    ui.quit();
                }
                return;
            }
        };
        let note = match op {
            Op::Unlock => "Unlocked.".to_string(),
            Op::Lock => "Locked.".to_string(),
            Op::CreateKeyring => "Created the keyring.".to_string(),
            Op::DeleteKeyring => {
                self.kr.ring = None;
                "Deleted the keyring.".to_string()
            }
            Op::Rename => "Renamed the keyring.".to_string(),
            Op::Default => "Changed the default keyring.".to_string(),
            Op::CreateItem => {
                self.kr.pending_select = done.created.clone();
                "Created the item.".to_string()
            }
            Op::Save => {
                if let Some(c) = &mut self.kr.current {
                    c.dirty = false;
                    c.secret_dirty = false;
                    c.modified = 0;
                }
                "Saved.".to_string()
            }
            Op::Delete => {
                self.kr.current = None;
                self.kr_show_current(ui);
                "Deleted.".to_string()
            }
        };
        self.say(ui, note);
        if op == Op::Lock && self.kr.quitting {
            ui.quit();
            return;
        }
        self.kr_refresh(ui);
    }

    pub(crate) fn kr_dialog(&mut self, ui: &mut Ui, p: Pending, mut r: DialogResult) {
        match p {
            Pending::NewItem(paths) => {
                if r.is(dialogs::OK) {
                    self.kr_create_item(ui, &paths, &mut r);
                }
            }
            Pending::NewKeyring => {
                if r.is(dialogs::OK) {
                    let name = r
                        .text(dialogs::VALUE)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if name.is_empty() {
                        self.problem(ui, "A keyring needs a name.");
                    } else {
                        self.kr_send(ui, Req::CreateCollection(name));
                    }
                }
            }
            Pending::Rename(path) => {
                if r.is(dialogs::OK) {
                    let name = r
                        .text(dialogs::VALUE)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if !name.is_empty() {
                        self.kr_send(ui, Req::Rename(path, name));
                    }
                }
            }
            Pending::DeleteItems(paths) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.kr_send(ui, Req::Delete(paths));
                }
            }
            Pending::DeleteKeyring(path) if r.is(MESSAGE_CONFIRM) => {
                self.kr_forget(ui);
                self.kr_send(ui, Req::DeleteCollection(path));
            }
            _ => {}
        }
    }

    pub(crate) fn kr_fill_secret(&mut self, ui: &mut Ui, text: &str) {
        ui.update(self.kr.pw.detail.secret, |t| t.set_value(text));
        if let Some(c) = &mut self.kr.current {
            c.secret_dirty = true;
        }
        self.kr_mark_dirty(ui);
    }

    fn kr_create_item(&mut self, ui: &mut Ui, paths: &[String], r: &mut DialogResult) {
        let label = r
            .text(dialogs::LABEL)
            .unwrap_or_default()
            .trim()
            .to_string();
        if label.is_empty() {
            self.problem(ui, "An item needs a label.");
            return;
        }
        let collection = r
            .index(dialogs::KEYRING)
            .and_then(|i| paths.get(i))
            .or(paths.first())
            .cloned();
        let Some(collection) = collection else { return };
        let secret = if r.bool(dialogs::GENERATE) == Some(true) {
            let presets = generate::presets_from_config(&self.config.generator.presets);
            let recipe = presets
                .get(generate::default_index(&presets))
                .map(|p| p.recipe.clone())
                .unwrap_or_default();
            match generate::generate(&recipe) {
                Ok(g) => g.secret,
                Err(e) => {
                    self.problem(ui, e);
                    return;
                }
            }
        } else {
            Secret::new(r.take_text(dialogs::SECRET).unwrap_or_default())
        };
        let mut attributes = BTreeMap::new();
        attributes.insert(SCHEMA_ATTRIBUTE.to_string(), GENERIC_SCHEMA.to_string());
        for (key, field) in [(USERNAME, dialogs::USERNAME), (URL, dialogs::URL)] {
            let v = r.text(field).unwrap_or_default().trim().to_string();
            if !v.is_empty() {
                attributes.insert(key.to_string(), v);
            }
        }
        self.kr_send(
            ui,
            Req::Create(NewItem {
                collection,
                label,
                attributes,
                secret,
            }),
        );
    }

    fn kr_select_ring(&mut self, ui: &mut Ui, index: usize) {
        self.kr.ring = index
            .checked_sub(1)
            .and_then(|i| self.kr.collections.get(i))
            .map(|c| c.path.clone());
        self.kr.current = None;
        self.kr_show_current(ui);
        self.kr_rebuild_items(ui);
        self.kr_sync_actions(ui);
    }

    fn kr_activate_ring(&mut self, ui: &mut Ui, index: usize) {
        let locked = index
            .checked_sub(1)
            .and_then(|i| self.kr.collections.get(i))
            .filter(|c| c.locked)
            .map(|c| c.path.clone());
        if let Some(p) = locked {
            self.kr_send(ui, Req::Unlock(vec![p]));
        }
    }

    fn kr_item_selected(&mut self, ui: &mut Ui, key: Option<u64>) {
        let entry = key.and_then(|k| self.kr.shown.iter().find(|e| key_of(&e.path) == k).cloned());
        match entry {
            Some(e) => {
                if self.kr.current.as_ref().is_none_or(|c| c.path != e.path) {
                    self.kr_open_entry(ui, &e);
                }
            }
            None => {
                let multiple = ui
                    .get(self.kr.pw.items)
                    .is_some_and(|t| t.selected_keys().len() > 1);
                if !multiple {
                    self.kr.current = None;
                    self.kr_show_current(ui);
                }
            }
        }
        self.kr_sync_actions(ui);
    }

    fn kr_attr_edited(&mut self, ui: &mut Ui, key: u64, column: usize, text: String) {
        let Some(c) = &mut self.kr.current else {
            return;
        };
        let Some(i) = (0..c.rows.len()).find(|i| key_of(&i.to_string()) == key) else {
            return;
        };
        if let Some(row) = c.rows.get_mut(i) {
            if column == 0 {
                row.0 = text;
            } else {
                row.1 = text;
            }
        }
        let rows = attr_rows(&c.rows);
        set_rows(ui, self.kr.pw.detail.attrs, rows);
        self.kr_mark_dirty(ui);
    }

    fn kr_add_attribute(&mut self, ui: &mut Ui) {
        let Some(c) = &mut self.kr.current else {
            return;
        };
        c.rows.push((String::new(), String::new()));
        let n = c.rows.len().saturating_sub(1);
        let rows = attr_rows(&c.rows);
        ui.update(self.kr.pw.detail.attrs, |t| {
            t.update(|m| *m = rows);
            t.begin_edit(key_of(&n.to_string()), 0)
        });
        self.kr_mark_dirty(ui);
    }

    fn kr_remove_attribute(&mut self, ui: &mut Ui) {
        let key = ui.get(self.kr.pw.detail.attrs).and_then(Tbl::cursor_key);
        let Some(c) = &mut self.kr.current else {
            return;
        };
        let Some(i) = key.and_then(|k| (0..c.rows.len()).find(|i| key_of(&i.to_string()) == k))
        else {
            return;
        };
        c.rows.remove(i);
        let rows = attr_rows(&c.rows);
        set_rows(ui, self.kr.pw.detail.attrs, rows);
        self.kr_mark_dirty(ui);
    }

    pub(crate) fn kr_generator(&mut self, ui: &mut Ui, fill: Fill) {
        let presets = generate::presets_from_config(&self.config.generator.presets);
        let selected = generate::default_index(&presets);
        let accept = if fill == Fill::Copy { "Copy" } else { "Use" };
        let spec = gen_dialog::generator(self.component.clone(), presets, selected, accept, None);
        self.open(ui, spec, Pending::Generator(fill));
    }

    pub(crate) fn kr_clicked(&mut self, ui: &mut Ui, w: WidgetId) {
        let d = &self.kr.pw.detail;
        if w == d.copy.id() {
            self.kr_copy_secret(ui);
        } else if w == d.generate.id() {
            self.kr_generator(ui, Fill::Keyring);
        } else if w == d.add.id() {
            self.kr_add_attribute(ui);
        } else if w == d.remove.id() {
            self.kr_remove_attribute(ui);
        } else if w == d.save.id() {
            self.kr_save(ui);
        } else if w == d.revert.id() {
            self.kr_revert(ui);
        }
    }

    pub(crate) fn kr_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        match e {
            Event::SelectionChanged(w, i) if w == self.kr.pw.rings.id() => {
                self.kr_select_ring(ui, i);
                None
            }
            Event::Activated(w, i) if w == self.kr.pw.rings.id() => {
                self.kr_activate_ring(ui, i);
                None
            }
            Event::RowSelected(w, key) if w == self.kr.pw.items.id() => {
                self.kr_item_selected(ui, key);
                None
            }
            Event::RowActivated(w, _) if w == self.kr.pw.items.id() => {
                self.kr_copy_secret(ui);
                None
            }
            Event::SortRequested(w, col, dir) if w == self.kr.pw.items.id() => {
                self.kr.sort = (col, dir);
                ui.update(self.kr.pw.items, |t| t.set_sort(Some((col, dir))));
                self.kr_rebuild_items(ui);
                None
            }
            Event::CellEdited(w, key, col, text) if w == self.kr.pw.detail.attrs.id() => {
                self.kr_attr_edited(ui, key, col, text);
                None
            }
            Event::Changed(w) if w == self.kr.pw.search.id() => {
                self.kr_rebuild_items(ui);
                None
            }
            Event::Changed(w)
                if w == self.kr.pw.detail.label.id() || w == self.kr.pw.detail.notes.id() =>
            {
                self.kr_mark_dirty(ui);
                None
            }
            Event::Changed(w) if w == self.kr.pw.detail.secret.id() => {
                if let Some(c) = &mut self.kr.current {
                    c.secret_dirty = true;
                }
                self.kr_mark_dirty(ui);
                None
            }
            Event::Clicked(w) if self.kr.owns(w) => {
                self.kr_clicked(ui, w);
                None
            }
            other => Some(other),
        }
    }
}
