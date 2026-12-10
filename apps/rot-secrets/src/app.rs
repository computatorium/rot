use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rot_core::config::{LayerTexts, Loaded};
use rot_desktop::secrets::{CollectionInfo, ItemUpdate, SCHEMA_ATTRIBUTE, SecretsError};
use rot_sys::secret::Secret;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, Button, ClipData, Column, ColumnWidth, Container, DialogId, DialogResult,
    Direction, Event, FileDialog, Id, JobFailed, Label, Layout, List, ListRow, MESSAGE_CONFIRM,
    MenuItem, MenuSpec, Message, MessageDialog, SearchField, SidebarStack, SortDir, Space,
    SplitPane, StatusBar, Switch, Table, TextArea, TextInput, Tone, ToolItem, Toolbar, Ui, Waker,
    WidgetId,
};
use rot_vault::generate;

use crate::config::Config;
use crate::dialogs;
use crate::gen_dialog;
use crate::keypage::{KeysPage, Work};
use crate::model::{
    Entry, GENERIC_SCHEMA, NOTES, TextRows, URL, USERNAME, key_of, set_rows, sort_entries,
};
use crate::service::{self, NewItem, Op, Req, Service, Snapshot};
use crate::{clip, import};

pub type Tbl = Table<TextRows>;

const IDLE_TICK: Duration = Duration::from_secs(20);
const QUIT_GRACE: Duration = Duration::from_secs(4);
const PAGES: [&str; 2] = ["passwords", "keys"];
const NO_PROVIDER: &str = "No Secret Service provider is running. Install gnome-keyring (or enable KeePassXC's Secret Service integration) and log in again.";

pub enum Local {
    ClearClip(u64),
    Hide(u64),
    Idle,
    ForceQuit,
}

pub enum Pending {
    NewItem(Vec<String>),
    NewKeyring,
    Rename(String),
    DeleteItems(Vec<String>),
    DeleteKeyring(String),
    Generator(bool),
    ImportFile,
    ImportKdbx,
    KdbxPassword(PathBuf),
    SshImport,
    SshGenerate,
    GpgGenerate,
    SshAgent(PathBuf),
    GpgImport,
    GpgExport(String),
    DeleteSsh(PathBuf),
    DeleteGpg(String),
}

struct Detail {
    label: Id<TextInput>,
    secret: Id<TextInput>,
    show: Id<Switch>,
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

pub struct Secrets {
    pub(crate) waker: Option<Waker>,
    service: Option<Service>,
    pub(crate) config: Config,
    component: Component,
    preferences: Option<Option<String>>,
    pub(crate) stack: Id<SidebarStack>,
    pub(crate) status: Id<StatusBar>,
    pw: Passwords,
    pub(crate) keys: KeysPage,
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
    clip: Option<ClipData>,
    clip_token: u64,
    reveal_token: u64,
    activity: Instant,
    quitting: bool,
    pub(crate) tags: Vec<(DialogId, Pending)>,
    pub(crate) page: usize,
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

impl Secrets {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        preferences: Option<Option<String>>,
    ) -> Secrets {
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        ui.add(root, menu_bar(), Layout::default());
        let stack = ui.add(
            root,
            SidebarStack::new(["Passwords", "Keys"]).fixed_width(),
            Layout::row().align(Align::Stretch).grow(1.0),
        );
        let pw = Self::build_passwords(ui, stack);
        let keys = KeysPage::build(ui, stack);
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let problem = problem_line(&loaded.problems);
        let config = loaded.value;
        let page = PAGES
            .iter()
            .position(|p| *p == config.secrets.page)
            .unwrap_or(0);
        let mut s = Secrets {
            waker: None,
            service: None,
            config,
            component,
            preferences,
            stack,
            status,
            pw,
            keys,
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
            clip: None,
            clip_token: 0,
            reveal_token: 0,
            activity: Instant::now(),
            quitting: false,
            tags: Vec::new(),
            page,
        };
        s.bind_keys(ui);
        if let Some(p) = problem {
            s.problem(ui, p);
        }
        s.show_current(ui);
        s.sync_actions(ui);
        s.goto(ui, page);
        s
    }

    fn build_passwords(ui: &mut Ui, stack: Id<SidebarStack>) -> Passwords {
        let m = ui.theme().metrics;
        let page = ui.add(
            stack,
            Container::new(),
            column_layout().pad(Space::Sm).grow(1.0),
        );
        let notice = ui.add(page, Label::new("").wrap(true), Layout::default());
        let body = ui.add(page, Container::new(), column_layout().grow(1.0));
        let bar = ui.add(body, Container::new(), row_layout());
        let toolbar = ui.add(
            bar,
            Toolbar::new(vec![
                tool("new_item", "New item"),
                tool("new_keyring", "New keyring"),
                tool("copy_secret", "Copy secret"),
                tool("copy_username", "Copy username"),
                tool("delete", "Delete"),
                ToolItem::separator(),
                tool("lock", "Lock or unlock"),
                tool("lock_all", "Lock all"),
                tool("generate", "Generator"),
            ]),
            Layout::default().grow(1.0),
        );
        let search = ui.add(
            bar,
            SearchField::new().placeholder("Search"),
            Layout::default().width(m.search_w),
        );
        let outer = ui.add(
            body,
            SplitPane::new(Direction::Row)
                .position(m.sidebar_w)
                .min(m.sidebar_w * 0.5, m.dialog_normal),
            Layout::default().grow(1.0),
        );
        let rings = ui.add(
            outer,
            List::new(vec![ListRow::new("All items")]).visible_rows(6),
            Layout::default(),
        );
        let inner = ui.add(
            outer,
            SplitPane::new(Direction::Row)
                .position(m.dialog_normal)
                .min(m.dialog_narrow, m.dialog_narrow),
            Layout::default(),
        );
        let menu = rot_ui::Menu::new(vec![
            MenuItem::new("Copy &secret", "copy_secret"),
            MenuItem::new("Copy &username", "copy_username"),
            MenuItem::separator(),
            MenuItem::new("&Delete", "delete"),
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
        let detail = Self::build_detail(ui, inner);
        Passwords {
            notice,
            body,
            toolbar,
            search,
            rings,
            items,
            detail,
        }
    }

    fn build_detail(ui: &mut Ui, parent: Id<SplitPane>) -> Detail {
        let root = ui.add(parent, Container::new(), column_layout().pad(Space::Sm));
        ui.add(root, Label::new("Label"), Layout::default());
        let label = ui.add(root, TextInput::new(), Layout::default());
        ui.add(root, Label::new("Secret"), Layout::default());
        let row = ui.add(root, Container::new(), row_layout());
        let secret = ui.add(row, TextInput::password(), Layout::default().grow(1.0));
        let show = ui.add(row, Switch::new("Show", false), Layout::default());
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
            show,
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

    pub(crate) fn say(&mut self, ui: &mut Ui, t: impl Into<String>) {
        let t = t.into().split_whitespace().collect::<Vec<_>>().join(" ");
        ui.update(self.status, |s| s.set_message(t, Tone::Normal));
    }

    pub(crate) fn problem(&mut self, ui: &mut Ui, t: impl Into<String>) {
        let t = t.into();
        ui.update(self.status, |s| s.set_message(t, Tone::Urgent));
    }

    fn bind_keys(&mut self, ui: &mut Ui) {
        if let Some(msg) = problem_line(&self.component.bind(ui, &self.config.keys)) {
            self.problem(ui, msg);
        }
    }

    pub(crate) fn tag(&mut self, id: DialogId, p: Pending) {
        self.tags.push((id, p));
    }

    pub(crate) fn open(&mut self, ui: &mut Ui, spec: rot_ui::DialogSpec, p: Pending) {
        let id = ui.open_dialog(spec);
        self.tag(id, p);
    }

    pub(crate) fn send(&mut self, ui: &mut Ui, req: Req) {
        let ok = self.service.as_ref().is_some_and(|s| s.send(req));
        if !ok {
            self.problem(ui, "The Secret Service worker is not running.");
        }
    }

    fn request_refresh(&mut self, ui: &mut Ui) {
        if self.refreshing {
            self.stale = true;
            return;
        }
        self.refreshing = true;
        self.send(ui, Req::Refresh);
    }

    fn error(&mut self, ui: &mut Ui, what: &str, e: &SecretsError) {
        match e {
            SecretsError::NoProvider => self.set_no_provider(ui, true),
            SecretsError::Dismissed => self.say(ui, format!("{what} cancelled.")),
            other => self.problem(ui, format!("{what} failed: {other}")),
        }
    }

    fn set_no_provider(&mut self, ui: &mut Ui, on: bool) {
        self.no_provider = on;
        let text = if on { NO_PROVIDER } else { "" };
        ui.update(self.pw.notice, |l| l.set_text(text));
        ui.set_hidden(self.pw.notice, !on);
        ui.set_hidden(self.pw.body, on);
        self.sync_actions(ui);
    }

    fn ring_info(&self) -> Option<&CollectionInfo> {
        let p = self.ring.as_deref()?;
        self.collections.iter().find(|c| c.path == p)
    }

    fn unlocked(&self) -> Vec<&CollectionInfo> {
        self.collections.iter().filter(|c| !c.locked).collect()
    }

    fn apply_snapshot(&mut self, ui: &mut Ui, snap: Snapshot) {
        self.set_no_provider(ui, false);
        self.collections = snap.collections;
        let mut entries = Vec::new();
        for (path, items) in snap.items {
            let label = self
                .collections
                .iter()
                .find(|c| c.path == path)
                .map(|c| c.label.clone())
                .unwrap_or_default();
            for info in items {
                entries.push(Entry::new(info, &path, &label));
            }
        }
        self.entries = entries;
        if self
            .ring
            .as_ref()
            .is_some_and(|r| !self.collections.iter().any(|c| &c.path == r))
        {
            self.ring = None;
        }
        self.rebuild_rings(ui);
        self.rebuild_items(ui);
        match self.pending_select.take() {
            Some(p) if self.shown.iter().any(|e| e.path == p) => self.select_path(ui, &p),
            other => {
                self.pending_select = other;
                self.reconcile_current(ui);
            }
        }
        self.sync_actions(ui);
    }

    fn rebuild_rings(&mut self, ui: &mut Ui) {
        let mut rows = vec![ListRow::new("All items").detail(rot_core::fmt::count(
            self.entries.len(),
            "item",
            "items",
        ))];
        for c in &self.collections {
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
            .ring
            .as_ref()
            .and_then(|r| self.collections.iter().position(|c| &c.path == r))
            .map_or(0, |i| i + 1);
        ui.update(self.pw.rings, |l| {
            l.set_rows(rows);
            l.set_value(Some(selected))
        });
    }

    fn rebuild_items(&mut self, ui: &mut Ui) {
        let needle = ui
            .get(self.pw.search)
            .map(|s| s.value().to_string())
            .unwrap_or_default();
        let mut shown: Vec<Entry> = self
            .entries
            .iter()
            .filter(|e| self.ring.as_ref().is_none_or(|r| &e.collection == r))
            .filter(|e| needle.is_empty() || e.matches(&needle))
            .cloned()
            .collect();
        sort_entries(&mut shown, self.sort.0, self.sort.1);
        let rows = TextRows::keyed(shown.iter().map(|e| (e.path.clone(), e.cells())));
        self.shown = shown;
        let all = self.ring.is_none();
        let keep: Vec<u64> = self.current.iter().map(|c| key_of(&c.path)).collect();
        ui.update(self.pw.items, |t| {
            t.update(|m| *m = rows);
            t.set_column_visible(3, all);
            t.select_keys(&keep)
        });
        let hint = match self.ring_info() {
            Some(c) if c.locked => "This keyring is locked. Press Enter on it to unlock.",
            _ if self.shown.is_empty() && self.entries.is_empty() => {
                "No items yet. Press Ctrl+N to add one."
            }
            _ => "",
        };
        let hint = hint.to_string();
        if !hint.is_empty() {
            self.say(ui, hint);
        }
    }

    fn reconcile_current(&mut self, ui: &mut Ui) {
        let Some(cur) = &self.current else { return };
        let found = self.entries.iter().find(|e| e.path == cur.path).cloned();
        match found {
            None => {
                self.current = None;
                self.show_current(ui);
            }
            Some(e) => {
                let changed = e.modified != cur.modified;
                if changed && !cur.dirty {
                    self.open_entry(ui, &e);
                }
            }
        }
    }

    fn select_path(&mut self, ui: &mut Ui, path: &str) {
        let key = key_of(path);
        ui.update(self.pw.items, |t| t.select_keys(&[key]));
        if let Some(e) = self.shown.iter().find(|e| e.path == path).cloned() {
            self.open_entry(ui, &e);
        }
    }

    fn open_entry(&mut self, ui: &mut Ui, e: &Entry) {
        self.reveal(ui, false);
        let rows: Vec<(String, String)> = e
            .attributes
            .iter()
            .filter(|(k, _)| k.as_str() != SCHEMA_ATTRIBUTE && k.as_str() != NOTES)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.current = Some(Current {
            path: e.path.clone(),
            label: e.label.clone(),
            attributes: e.attributes.clone(),
            modified: e.modified,
            rows,
            readable: false,
            dirty: false,
            secret_dirty: false,
        });
        ui.update(self.pw.detail.secret, |t| t.set_value(""));
        self.show_current(ui);
        self.send(ui, Req::Secret(e.path.clone()));
    }

    fn show_current(&mut self, ui: &mut Ui) {
        let d = &self.pw.detail;
        let (label, notes, info, rows) = match &self.current {
            Some(c) => (
                c.label.clone(),
                c.attributes.get(NOTES).cloned().unwrap_or_default(),
                format!(
                    "Created {}. Modified {}.",
                    self.created_text(&c.path),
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
        if self.current.is_none() {
            ui.update(d.secret, |t| t.set_value(""));
        }
        self.sync_actions(ui);
    }

    fn created_text(&self, path: &str) -> String {
        self.entries
            .iter()
            .find(|e| e.path == path)
            .map(|e| rot_core::fmt::datetime(e.created))
            .unwrap_or_default()
    }

    fn sync_actions(&mut self, ui: &mut Ui) {
        let d = &self.pw.detail;
        let have = self.current.is_some();
        let readable = self.current.as_ref().is_some_and(|c| c.readable);
        let dirty = self.current.as_ref().is_some_and(|c| c.dirty);
        let any_unlocked = !self.unlocked().is_empty();
        ui.set_disabled(d.label, !have);
        ui.set_disabled(d.secret, !readable);
        ui.set_disabled(d.show, !readable);
        ui.set_disabled(d.copy, !readable);
        ui.set_disabled(d.generate, !readable);
        ui.set_disabled(d.attrs, !have);
        ui.set_disabled(d.add, !have);
        ui.set_disabled(d.remove, !have);
        ui.set_disabled(d.notes, !have);
        ui.set_disabled(d.save, !dirty);
        ui.set_disabled(d.revert, !dirty);
        let selected = ui.get(self.pw.items).map_or(0, |t| t.selected_keys().len());
        ui.update(self.pw.toolbar, |t| {
            t.set_enabled("new_item", any_unlocked);
            t.set_enabled("copy_secret", readable);
            t.set_enabled("copy_username", have);
            t.set_enabled("delete", selected > 0);
            t.set_enabled("lock_all", any_unlocked)
        });
    }

    pub(crate) fn goto(&mut self, ui: &mut Ui, page: usize) {
        self.page = page;
        ui.update(self.stack, |s| s.set_value(page));
        if page == 0 {
            ui.set_focus(Some(self.pw.items.id()));
        } else {
            self.keys_shown(ui);
        }
    }

    fn reveal(&mut self, ui: &mut Ui, on: bool) {
        let d = &self.pw.detail;
        ui.update(d.show, |s| s.set_value(on));
        ui.update(d.secret, |t| t.set_shown(on));
        self.reveal_token += 1;
        let secs = u64::from(self.config.secrets.reveal_seconds);
        if on
            && secs > 0
            && let Some(w) = &self.waker
        {
            w.send_after(Duration::from_secs(secs), Local::Hide(self.reveal_token));
        }
    }

    pub(crate) fn copy_plain(&mut self, ui: &mut Ui, text: String, what: &str) {
        ui.set_clipboard(ClipData::text(text));
        self.say(ui, format!("Copied {what}."));
    }

    fn copy_secret_text(&mut self, ui: &mut Ui, text: &str, what: &str) {
        self.clear_clip(ui);
        let data = clip::secret(text);
        ui.set_clipboard(data.clone());
        self.clip = Some(data);
        self.clip_token += 1;
        let secs = u64::from(self.config.secrets.clear_seconds);
        if secs > 0 {
            if let Some(w) = &self.waker {
                w.send_after(Duration::from_secs(secs), Local::ClearClip(self.clip_token));
            }
            self.say(
                ui,
                format!("Copied {what}. The clipboard is cleared in {secs} s."),
            );
        } else {
            self.say(ui, format!("Copied {what}."));
        }
    }

    fn clear_clip(&mut self, ui: &mut Ui) {
        if let Some(d) = self.clip.take() {
            ui.clear_clipboard_if(d);
        }
    }

    fn forget(&mut self, ui: &mut Ui) {
        self.reveal(ui, false);
        self.clear_clip(ui);
        ui.update(self.pw.detail.secret, |t| t.set_value(""));
        self.current = None;
        self.show_current(ui);
    }

    fn secret_input(&self, ui: &Ui) -> Option<String> {
        ui.get(self.pw.detail.secret).map(|t| t.value().to_string())
    }

    fn copy_secret(&mut self, ui: &mut Ui) {
        if !self.current.as_ref().is_some_and(|c| c.readable) {
            self.say(ui, "Select an unlocked item first.");
            return;
        }
        if let Some(text) = self.secret_input(ui) {
            let text = zeroize::Zeroizing::new(text);
            self.copy_secret_text(ui, &text, "the secret");
        }
    }

    fn copy_username(&mut self, ui: &mut Ui) {
        let name = self
            .current
            .as_ref()
            .and_then(|c| self.entries.iter().find(|e| e.path == c.path))
            .map(|e| e.username.clone())
            .filter(|n| !n.is_empty());
        match name {
            Some(n) => self.copy_plain(ui, n, "the username"),
            None => self.say(ui, "This item has no username."),
        }
    }

    fn mark_dirty(&mut self, ui: &mut Ui) {
        if let Some(c) = &mut self.current
            && !c.dirty
        {
            c.dirty = true;
            self.sync_actions(ui);
        }
    }

    fn read_attrs(&self, ui: &Ui) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        if let Some(c) = &self.current {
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
            .get(self.pw.detail.notes)
            .map(TextArea::text)
            .unwrap_or_default();
        if !notes.is_empty() {
            out.insert(NOTES.to_string(), notes);
        }
        out
    }

    fn save(&mut self, ui: &mut Ui) {
        let Some(c) = &self.current else { return };
        if !c.dirty {
            return;
        }
        let label = ui
            .get(self.pw.detail.label)
            .map(|t| t.value().trim().to_string())
            .unwrap_or_default();
        if label.is_empty() {
            self.problem(ui, "An item needs a label.");
            return;
        }
        let attrs = self.read_attrs(ui);
        let mut u = ItemUpdate::default();
        let Some(c) = &self.current else { return };
        if label != c.label {
            u.label = Some(label);
        }
        if attrs != c.attributes {
            u.attributes = Some(attrs);
        }
        if c.secret_dirty && c.readable {
            u.secret = self.secret_input(ui).map(Secret::new);
        }
        let path = c.path.clone();
        self.send(ui, Req::Update(path, u));
    }

    fn revert(&mut self, ui: &mut Ui) {
        let Some(path) = self.current.as_ref().map(|c| c.path.clone()) else {
            return;
        };
        if let Some(e) = self.entries.iter().find(|e| e.path == path).cloned() {
            self.open_entry(ui, &e);
        }
    }

    fn new_item(&mut self, ui: &mut Ui) {
        let open = self.unlocked();
        if open.is_empty() {
            self.say(ui, "Unlock a keyring first.");
            return;
        }
        let paths: Vec<String> = open.iter().map(|c| c.path.clone()).collect();
        let labels: Vec<String> = open.iter().map(|c| c.label.clone()).collect();
        let preferred = self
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

    fn selected_entries(&self, ui: &Ui) -> Vec<Entry> {
        let keys = ui
            .get(self.pw.items)
            .map(Tbl::selected_keys)
            .unwrap_or_default();
        self.shown
            .iter()
            .filter(|e| keys.contains(&key_of(&e.path)))
            .cloned()
            .collect()
    }

    fn delete_command(&mut self, ui: &mut Ui) {
        if ui.focused() == Some(self.pw.rings.id()) {
            self.delete_keyring(ui);
            return;
        }
        let picked = self.selected_entries(ui);
        if picked.is_empty() {
            self.say(ui, "Select the items to delete.");
            return;
        }
        let paths: Vec<String> = picked.iter().map(|e| e.path.clone()).collect();
        if !self.config.secrets.confirm_delete {
            self.send(ui, Req::Delete(paths));
            return;
        }
        let mut m = MessageDialog::confirm(
            "Delete items",
            format!(
                "Delete {}? This cannot be undone.",
                rot_core::fmt::count(picked.len(), "item", "items")
            ),
            "Delete",
        );
        for e in picked.iter().take(8) {
            m = m.change(e.label.clone());
        }
        self.open(ui, m.spec(), Pending::DeleteItems(paths));
    }

    fn delete_keyring(&mut self, ui: &mut Ui) {
        let Some(c) = self.ring_info().cloned() else {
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
        );
        self.open(ui, m.spec(), Pending::DeleteKeyring(c.path));
    }

    fn lock_toggle(&mut self, ui: &mut Ui) {
        let targets: Vec<&CollectionInfo> = match self.ring_info() {
            Some(c) => vec![c],
            None => self.collections.iter().collect(),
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
            self.forget(ui);
            self.send(ui, Req::Lock(paths));
        } else {
            self.send(ui, Req::Unlock(paths));
        }
    }

    fn lock_all(&mut self, ui: &mut Ui) {
        let paths: Vec<String> = self.unlocked().iter().map(|c| c.path.clone()).collect();
        self.forget(ui);
        if !paths.is_empty() {
            self.send(ui, Req::Lock(paths));
        }
    }

    fn generator(&mut self, ui: &mut Ui, fill: bool) {
        let presets = generate::presets_from_config(&self.config.generator.presets);
        let selected = generate::default_index(&presets);
        let spec = gen_dialog::generator(
            self.component.clone(),
            presets,
            selected,
            if fill { "Use" } else { "Copy" },
        );
        self.open(ui, spec, Pending::Generator(fill));
    }

    fn import_csv(&mut self, ui: &mut Ui) {
        if self.unlocked().is_empty() {
            self.say(ui, "Unlock a keyring first.");
            return;
        }
        let d = FileDialog::open()
            .title("Import CSV")
            .filter("CSV files", &["*.csv"])
            .filter("All files", &["*"]);
        let id = ui.open_file_dialog(d);
        self.tag(id, Pending::ImportFile);
    }

    fn import_kdbx(&mut self, ui: &mut Ui) {
        if self.unlocked().is_empty() {
            self.say(ui, "Unlock a keyring first.");
            return;
        }
        let d = FileDialog::open()
            .title("Import KeePass database")
            .filter("KeePass databases", &["*.kdbx", "*.kdb"])
            .filter("All files", &["*"]);
        let id = ui.open_file_dialog(d);
        self.tag(id, Pending::ImportKdbx);
    }

    fn import_target(&self) -> Option<String> {
        self.ring
            .clone()
            .filter(|r| self.collections.iter().any(|c| &c.path == r && !c.locked))
            .or_else(|| {
                self.unlocked()
                    .iter()
                    .find(|c| c.default)
                    .or(self.unlocked().first())
                    .map(|c| c.path.clone())
            })
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        match c {
            "quit" | "close" => self.quit(ui),
            "help" => {
                ui.open_dialog(rot_ui::standard::help_dialog("Secrets", crate::USAGE));
            }
            "about" => {
                ui.open_dialog(rot_ui::standard::about_dialog(
                    "Rot Secrets",
                    env!("CARGO_PKG_VERSION"),
                    "Passwords, keyrings, SSH keys and OpenPGP keys.",
                ));
            }
            "preferences" => {
                if let Some(e) = self.component.open_preferences(ui, None) {
                    self.problem(ui, e);
                }
            }
            "find" => {
                self.goto(ui, 0);
                ui.set_focus(Some(self.pw.search.id()));
            }
            "refresh" => {
                self.request_refresh(ui);
                self.keys_reload(ui);
            }
            "page.passwords" => self.goto(ui, 0),
            "page.keys" => self.goto(ui, 1),
            "new_item" => self.new_item(ui),
            "new_keyring" => {
                let spec = dialogs::prompt(
                    "New keyring",
                    "Name the new keyring. Your provider asks for its password.",
                    "",
                    "Create",
                );
                self.open(ui, spec, Pending::NewKeyring);
            }
            "rename_keyring" => match self.ring_info().cloned() {
                Some(c) => {
                    let spec = dialogs::prompt(
                        "Rename keyring",
                        "Enter the new name.",
                        &c.label,
                        "Rename",
                    );
                    self.open(ui, spec, Pending::Rename(c.path));
                }
                None => self.say(ui, "Select a keyring first."),
            },
            "default_keyring" => match self.ring_info().map(|c| c.path.clone()) {
                Some(p) => self.send(ui, Req::SetDefault(p)),
                None => self.say(ui, "Select a keyring first."),
            },
            "delete_keyring" => self.delete_keyring(ui),
            "delete" => self.delete_command(ui),
            "save" => self.save(ui),
            "revert" => self.revert(ui),
            "copy_secret" => self.copy_secret(ui),
            "copy_username" => self.copy_username(ui),
            "reveal" => {
                if self.current.as_ref().is_some_and(|c| c.readable) {
                    let on = ui.get(self.pw.detail.show).is_some_and(Switch::value);
                    self.reveal(ui, !on);
                }
            }
            "generate" => self.generator(ui, false),
            "import_csv" => self.import_csv(ui),
            "import_kdbx" => self.import_kdbx(ui),
            "lock" => self.lock_toggle(ui),
            "lock_all" => self.lock_all(ui),
            other => self.keys_command(ui, other),
        }
    }

    fn quit(&mut self, ui: &mut Ui) {
        self.clear_clip(ui);
        self.reveal(ui, false);
        if self.config.secrets.lock_on_quit {
            let paths: Vec<String> = self.unlocked().iter().map(|c| c.path.clone()).collect();
            if !paths.is_empty() && !self.quitting {
                self.quitting = true;
                self.send(ui, Req::Lock(paths));
                if let Some(w) = &self.waker {
                    w.send_after(QUIT_GRACE, Local::ForceQuit);
                }
                return;
            }
        }
        ui.quit();
    }

    fn msg(&mut self, ui: &mut Ui, m: service::Msg) {
        match m {
            service::Msg::Snapshot(r) => {
                self.refreshing = false;
                match r {
                    Ok(s) => self.apply_snapshot(ui, s),
                    Err(e) => self.error(ui, "Reading the keyrings", &e),
                }
                if std::mem::take(&mut self.stale) {
                    self.request_refresh(ui);
                }
            }
            service::Msg::Changed => self.request_refresh(ui),
            service::Msg::Secret(path, r) => self.secret_loaded(ui, &path, r),
            service::Msg::Done(op, r) => self.done(ui, op, r),
        }
    }

    fn secret_loaded(&mut self, ui: &mut Ui, path: &str, r: Result<Secret, SecretsError>) {
        let current = self.current.as_ref().is_some_and(|c| c.path == path);
        if !current {
            return;
        }
        match r {
            Ok(s) => {
                ui.update(self.pw.detail.secret, |t| t.set_value(s.expose()));
                if let Some(c) = &mut self.current {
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
            Err(e) => self.error(ui, "Reading the secret", &e),
        }
        self.sync_actions(ui);
    }

    fn done(&mut self, ui: &mut Ui, op: Op, r: Result<service::Done, SecretsError>) {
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
            Op::Import => "Importing",
        };
        let done = match r {
            Ok(d) => d,
            Err(e) => {
                self.error(ui, what, &e);
                if op == Op::Lock || op == Op::Import {
                    self.request_refresh(ui);
                }
                if self.quitting {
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
                self.ring = None;
                "Deleted the keyring.".to_string()
            }
            Op::Rename => "Renamed the keyring.".to_string(),
            Op::Default => "Changed the default keyring.".to_string(),
            Op::CreateItem => {
                self.pending_select = done.created.clone();
                "Created the item.".to_string()
            }
            Op::Save => {
                if let Some(c) = &mut self.current {
                    c.dirty = false;
                    c.secret_dirty = false;
                    c.modified = 0;
                }
                "Saved.".to_string()
            }
            Op::Delete => {
                self.current = None;
                self.show_current(ui);
                "Deleted.".to_string()
            }
            Op::Import => format!(
                "Imported {}.",
                rot_core::fmt::count(done.count, "item", "items")
            ),
        };
        self.say(ui, note);
        if op == Op::Lock && self.quitting {
            ui.quit();
            return;
        }
        self.request_refresh(ui);
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, mut r: DialogResult) {
        let Some(i) = self.tags.iter().position(|(d, _)| *d == id) else {
            return;
        };
        let (_, p) = self.tags.swap_remove(i);
        match p {
            Pending::NewItem(paths) => {
                if r.is(dialogs::OK) {
                    self.create_item(ui, &paths, &mut r);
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
                        self.send(ui, Req::CreateCollection(name));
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
                        self.send(ui, Req::Rename(path, name));
                    }
                }
            }
            Pending::DeleteItems(paths) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.send(ui, Req::Delete(paths));
                }
            }
            Pending::DeleteKeyring(path) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.forget(ui);
                    self.send(ui, Req::DeleteCollection(path));
                }
            }
            Pending::Generator(fill) => {
                if let Some(text) = r.take_text(gen_dialog::PASSWORD)
                    && (r.is(dialogs::OK) || r.is(gen_dialog::COPY))
                {
                    let text = zeroize::Zeroizing::new(text);
                    if fill && r.is(dialogs::OK) {
                        ui.update(self.pw.detail.secret, |t| t.set_value(text.as_str()));
                        if let Some(c) = &mut self.current {
                            c.secret_dirty = true;
                        }
                        self.mark_dirty(ui);
                    } else {
                        self.copy_secret_text(ui, &text, "the password");
                    }
                }
            }
            Pending::ImportFile => {
                if r.is(rot_ui::FILE_OK) {
                    self.import_file(ui, r.paths().into_iter().next());
                }
            }
            Pending::ImportKdbx => {
                if r.is(rot_ui::FILE_OK)
                    && let Some(file) = r.paths().into_iter().next()
                {
                    let name = file
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    let spec = dialogs::passphrase(
                        "Import KeePass database",
                        &format!("Enter the master password of {name}."),
                        false,
                        "Import",
                    );
                    self.open(ui, spec, Pending::KdbxPassword(file));
                }
            }
            Pending::KdbxPassword(file) => {
                if r.is(dialogs::OK)
                    && let Some(target) = self.import_target()
                {
                    let password =
                        zeroize::Zeroizing::new(r.take_text(dialogs::SECRET).unwrap_or_default());
                    self.say(ui, "Reading the KeePass database\u{2026}");
                    self.job(ui, move || {
                        Work::Import(crate::kdbx::read(&file, &password, &target))
                    });
                }
            }
            other => self.keys_dialog(ui, other, r),
        }
    }

    fn create_item(&mut self, ui: &mut Ui, paths: &[String], r: &mut DialogResult) {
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
        self.send(
            ui,
            Req::Create(NewItem {
                collection,
                label,
                attributes,
                secret,
            }),
        );
    }

    fn import_file(&mut self, ui: &mut Ui, file: Option<PathBuf>) {
        let (Some(file), Some(target)) = (file, self.import_target()) else {
            return;
        };
        match import::read(&file, &target) {
            Ok(items) => self.send(ui, Req::Import(items)),
            Err(e) => self.problem(ui, format!("Importing failed: {e}")),
        }
    }

    fn select_ring(&mut self, ui: &mut Ui, index: usize) {
        self.ring = index
            .checked_sub(1)
            .and_then(|i| self.collections.get(i))
            .map(|c| c.path.clone());
        self.current = None;
        self.show_current(ui);
        self.rebuild_items(ui);
        self.sync_actions(ui);
    }

    fn activate_ring(&mut self, ui: &mut Ui, index: usize) {
        let locked = index
            .checked_sub(1)
            .and_then(|i| self.collections.get(i))
            .filter(|c| c.locked)
            .map(|c| c.path.clone());
        if let Some(p) = locked {
            self.send(ui, Req::Unlock(vec![p]));
        }
    }

    fn item_selected(&mut self, ui: &mut Ui, key: Option<u64>) {
        let entry = key.and_then(|k| self.shown.iter().find(|e| key_of(&e.path) == k).cloned());
        match entry {
            Some(e) => {
                if self.current.as_ref().is_none_or(|c| c.path != e.path) {
                    self.open_entry(ui, &e);
                }
            }
            None => {
                let multiple = ui
                    .get(self.pw.items)
                    .is_some_and(|t| t.selected_keys().len() > 1);
                if !multiple {
                    self.current = None;
                    self.show_current(ui);
                }
            }
        }
        self.sync_actions(ui);
    }

    fn attr_edited(&mut self, ui: &mut Ui, key: u64, column: usize, text: String) {
        let Some(c) = &mut self.current else { return };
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
        set_rows(ui, self.pw.detail.attrs, rows);
        self.mark_dirty(ui);
    }

    fn add_attribute(&mut self, ui: &mut Ui) {
        let Some(c) = &mut self.current else { return };
        c.rows.push((String::new(), String::new()));
        let n = c.rows.len().saturating_sub(1);
        let rows = attr_rows(&c.rows);
        ui.update(self.pw.detail.attrs, |t| {
            t.update(|m| *m = rows);
            t.begin_edit(key_of(&n.to_string()), 0)
        });
        self.mark_dirty(ui);
    }

    fn remove_attribute(&mut self, ui: &mut Ui) {
        let key = ui.get(self.pw.detail.attrs).and_then(Tbl::cursor_key);
        let Some(c) = &mut self.current else { return };
        let Some(i) = key.and_then(|k| (0..c.rows.len()).find(|i| key_of(&i.to_string()) == k))
        else {
            return;
        };
        c.rows.remove(i);
        let rows = attr_rows(&c.rows);
        set_rows(ui, self.pw.detail.attrs, rows);
        self.mark_dirty(ui);
    }

    fn clicked(&mut self, ui: &mut Ui, w: WidgetId) {
        let d = &self.pw.detail;
        if w == d.copy.id() {
            self.copy_secret(ui);
        } else if w == d.generate.id() {
            self.generator(ui, true);
        } else if w == d.add.id() {
            self.add_attribute(ui);
        } else if w == d.remove.id() {
            self.remove_attribute(ui);
        } else if w == d.save.id() {
            self.save(ui);
        } else if w == d.revert.id() {
            self.revert(ui);
        }
    }

    fn idle_check(&mut self, ui: &mut Ui) {
        let minutes = u64::from(self.config.secrets.auto_lock_minutes);
        if minutes > 0
            && self.activity.elapsed() >= Duration::from_secs(minutes * 60)
            && !self.unlocked().is_empty()
        {
            self.lock_all(ui);
            self.say(ui, "Locked after being idle.");
        }
        if let Some(w) = &self.waker {
            w.send_after(IDLE_TICK, Local::Idle);
        }
    }
}

fn attr_rows(rows: &[(String, String)]) -> TextRows {
    TextRows::keyed(
        rows.iter()
            .enumerate()
            .map(|(i, (k, v))| (i.to_string(), vec![k.clone(), v.clone()])),
    )
}

fn menu_bar() -> rot_ui::MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        zoom: false,
        fullscreen: false,
        file: vec![
            MenuItem::new("&New item", "new_item"),
            MenuItem::new("New &keyring", "new_keyring"),
            MenuItem::separator(),
            MenuItem::new("&Import CSV", "import_csv"),
            MenuItem::new("Import &KeePass database", "import_kdbx"),
        ],
        edit: vec![
            MenuItem::new("Copy &secret", "copy_secret"),
            MenuItem::new("Copy &username", "copy_username"),
            MenuItem::new("Show or &hide secret", "reveal"),
            MenuItem::separator(),
            MenuItem::new("&Save changes", "save"),
            MenuItem::new("&Revert changes", "revert"),
            MenuItem::new("&Delete", "delete"),
            MenuItem::separator(),
            MenuItem::new("&Find", "find"),
        ],
        view: vec![
            MenuItem::new("&Passwords", "page.passwords"),
            MenuItem::new("&Keys", "page.keys"),
            MenuItem::separator(),
            MenuItem::new("&Refresh", "refresh"),
        ],
        menus: vec![
            (
                "&Keyring".into(),
                vec![
                    MenuItem::new("&Lock or unlock", "lock"),
                    MenuItem::new("Lock &all", "lock_all"),
                    MenuItem::separator(),
                    MenuItem::new("&Rename", "rename_keyring"),
                    MenuItem::new("Make &default", "default_keyring"),
                    MenuItem::new("&Delete keyring", "delete_keyring"),
                ],
            ),
            (
                "&Tools".into(),
                vec![
                    MenuItem::new("Password &generator", "generate"),
                    MenuItem::separator(),
                    MenuItem::new("Generate &key", "key.generate"),
                    MenuItem::new("&Import key", "key.import"),
                    MenuItem::new("&Copy public key", "key.copy"),
                    MenuItem::new("&Export public key", "key.export"),
                    MenuItem::new("&Add key to agent", "key.agent"),
                    MenuItem::new("&Remove key from agent", "key.agent_remove"),
                    MenuItem::new("D&elete key", "key.delete"),
                ],
            ),
        ],
        help: Vec::new(),
    })
}

impl App for Secrets {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        if let Some(focus) = self.preferences.take()
            && let Some(e) = self.component.open_preferences(ui, focus.as_deref())
        {
            self.problem(ui, e);
        }
        self.waker = Some(waker.clone());
        match Service::start(waker.clone()) {
            Ok(s) => {
                self.service = Some(s);
                self.request_refresh(ui);
            }
            Err(e) => self.problem(ui, e),
        }
        waker.send_after(IDLE_TICK, Local::Idle);
        if self.page == 1 {
            self.keys_shown(ui);
        }
    }

    fn key(&mut self, _ui: &mut Ui, _k: &rot_ui::KeyPress) -> bool {
        self.activity = Instant::now();
        false
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<service::Msg>() {
            Ok(m) => return self.msg(ui, *m),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Local>() {
            Ok(l) => {
                match *l {
                    Local::ClearClip(t) if t == self.clip_token => self.clear_clip(ui),
                    Local::Hide(t) if t == self.reveal_token => self.reveal(ui, false),
                    Local::Idle => self.idle_check(ui),
                    Local::ForceQuit => ui.quit(),
                    _ => {}
                }
                return;
            }
            Err(m) => m,
        };
        let msg = match msg.downcast::<Work>() {
            Ok(w) => return self.work(ui, *w),
            Err(m) => m,
        };
        if let Ok(f) = msg.downcast::<JobFailed>() {
            self.problem(ui, f.to_string());
        }
    }

    fn config_changed(&mut self, ui: &mut Ui, texts: LayerTexts) {
        if !self.component.owns(&texts) {
            return;
        }
        let loaded = self.component.reload::<Config>(&texts);
        self.config = loaded.value;
        match problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.activity = Instant::now();
        match e {
            Event::CloseRequested => self.quit(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::Clicked(w) => self.clicked(ui, w),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::SelectionChanged(w, i) if w == self.stack.id() => self.goto(ui, i),
            Event::SelectionChanged(w, i) if w == self.pw.rings.id() => self.select_ring(ui, i),
            Event::Activated(w, i) if w == self.pw.rings.id() => self.activate_ring(ui, i),
            Event::RowSelected(w, key) if w == self.pw.items.id() => self.item_selected(ui, key),
            Event::RowActivated(w, _) if w == self.pw.items.id() => self.copy_secret(ui),
            Event::SortRequested(w, col, dir) if w == self.pw.items.id() => {
                self.sort = (col, dir);
                ui.update(self.pw.items, |t| t.set_sort(Some((col, dir))));
                self.rebuild_items(ui);
            }
            Event::CellEdited(w, key, col, text) if w == self.pw.detail.attrs.id() => {
                self.attr_edited(ui, key, col, text);
            }
            Event::Changed(w) if w == self.pw.search.id() => self.rebuild_items(ui),
            Event::Changed(w) if w == self.pw.detail.label.id() => self.mark_dirty(ui),
            Event::Changed(w) if w == self.pw.detail.notes.id() => self.mark_dirty(ui),
            Event::Changed(w) if w == self.pw.detail.secret.id() => {
                if let Some(c) = &mut self.current {
                    c.secret_dirty = true;
                }
                self.mark_dirty(ui);
            }
            Event::Toggled(w, on) if w == self.pw.detail.show.id() => self.reveal(ui, on),
            other => self.keys_event(ui, other),
        }
    }
}
