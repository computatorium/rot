use crate::cmd::Command;
use rot_ui::StatusReport;
use std::collections::HashMap;
use std::path::PathBuf;

use rot_ui::{
    Align, Button, ButtonStyle, Cell, Column, ColumnWidth, Container, Direction, Empty, Event, Id,
    Label, Layout, LevelMeter, List, ListRow, Menu, MenuItem, MessageDialog, Pane, SearchField,
    SortDir, Space, Span, SplitPane, Table, Tone, TreeCells, TreeData, TreeNode, Ui, WidgetId,
};
use rot_vault::edit::Edit;
use rot_vault::paths;
use rot_vault::view::{EntrySummary, GroupSummary};
use rot_vault::{Uuid, strength};

use super::health::HealthView;
use super::keyring::model::key_of;
use super::task::Task;
use super::{Page, Pending, Secrets};
use crate::worker::{How, Listing, Msg, Note, Req, Worker};

const BOLD: f32 = 700.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Locked,
    Opening,
    Open,
}

pub fn heading(text: &str) -> Label {
    Label::new(text).spans(vec![Span {
        weight: Some(BOLD),
        ..Span::new(0..text.len())
    }])
}

pub fn set_heading(label: &mut Label, text: &str) -> bool {
    let changed = label.set_text(text);
    label.set_spans(&[Span {
        weight: Some(BOLD),
        ..Span::new(0..text.len())
    }]) | changed
}

#[derive(Clone, Copy)]
pub struct StrengthMeter {
    root: Id<Container>,
    meter: Id<LevelMeter>,
}

impl StrengthMeter {
    pub fn build(ui: &mut Ui, parent: Id<Container>, name: &str) -> StrengthMeter {
        let root = ui.add(
            parent,
            Container::new(),
            Layout::column()
                .pad_xy(Space::Sm, Space::None)
                .align(Align::Stretch),
        );
        let meter = ui.add(
            root,
            LevelMeter::new(name).levels(2.0, 2.0).show_value(true),
            Layout::default(),
        );
        StrengthMeter { root, meter }
    }

    pub fn show(&self, ui: &mut Ui, password: &str, inputs: &[&str]) {
        ui.set_hidden(self.root, password.is_empty());
        if password.is_empty() {
            return;
        }
        let (score, _) = strength::score(password, inputs);
        let value = (f32::from(score) + 1.0) / 5.0;
        let label = strength::label(score).to_string();
        ui.update(self.meter, |m| {
            let a = m.set_value(value);
            let b = m.set_value_text(label);
            a || b
        });
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Filter {
    All,
    Favourites,
    Watchtower,
    Expiring,
    Trash,
    Tag(String),
}

impl Filter {
    fn accepts(&self, e: &EntrySummary) -> bool {
        let live = !e.in_trash;
        match self {
            Filter::All => live,
            Filter::Favourites => live && e.favourite,
            Filter::Watchtower => live && e.flags.any(),
            Filter::Expiring => live && (e.flags.expiring || e.flags.expired),
            Filter::Trash => e.in_trash,
            Filter::Tag(t) => live && e.tags.contains(t),
        }
    }

    fn label(&self) -> String {
        match self {
            Filter::All => "All items".to_string(),
            Filter::Favourites => "Favourites".to_string(),
            Filter::Watchtower => "Watchtower".to_string(),
            Filter::Expiring => "Expiring".to_string(),
            Filter::Trash => "Trash".to_string(),
            Filter::Tag(t) => t.clone(),
        }
    }
}

pub(super) enum Row {
    Group {
        path: Vec<String>,
        name: String,
        count: usize,
    },
    Entry {
        id: Uuid,
        name: String,
        username: String,
        status: &'static str,
        tone: Tone,
    },
}

#[derive(Default)]
pub struct Rows {
    map: HashMap<u64, Row>,
}

impl Rows {
    pub(super) fn set(&mut self, map: HashMap<u64, Row>) {
        self.map = map;
    }

    pub(super) fn row(&self, key: u64) -> Option<&Row> {
        self.map.get(&key)
    }
}

impl TreeCells for Rows {
    fn cell(&self, key: u64, column: usize) -> Cell<'_> {
        match (self.map.get(&key), column) {
            (Some(Row::Group { name, .. }), 0) => Cell::text(name.as_str()).bold(true),
            (Some(Row::Group { count, .. }), 1) => {
                Cell::text(rot_core::fmt::count(*count, "item", "items")).muted()
            }
            (Some(Row::Entry { name, .. }), 0) => Cell::text(name.as_str()),
            (Some(Row::Entry { username, .. }), 1) => Cell::text(username.as_str()).muted(),
            (
                Some(Row::Entry {
                    status: s, tone: t, ..
                }),
                2,
            ) => Cell::text(*s).tone(*t),
            _ => Cell::default(),
        }
    }
}

pub type VTree = Table<TreeData<Rows>>;

struct Build {
    rows: HashMap<u64, Row>,
    roots: Vec<TreeNode>,
    branches: Vec<(u64, Vec<TreeNode>)>,
}

fn group_key(path: &[String]) -> u64 {
    key_of(&format!("g:{}", paths::group_path(path)))
}

pub fn entry_key(id: Uuid) -> u64 {
    key_of(&paths::id_hex(id))
}

fn status_of(e: &EntrySummary) -> (&'static str, Tone) {
    let f = &e.flags;
    if f.pwned {
        ("Breached", Tone::Urgent)
    } else if f.expired {
        ("Expired", Tone::Urgent)
    } else if f.reused {
        ("Reused", Tone::Warning)
    } else if f.weak {
        ("Weak", Tone::Warning)
    } else if f.insecure {
        ("Insecure", Tone::Warning)
    } else if f.no_2fa {
        ("No 2FA", Tone::Warning)
    } else if f.old {
        ("Old", Tone::Warning)
    } else if f.expiring {
        ("Expiring", Tone::Warning)
    } else {
        ("", Tone::Normal)
    }
}

fn entry_row(e: &EntrySummary, name: String) -> Row {
    let (status, tone) = status_of(e);
    Row::Entry {
        id: e.id,
        name,
        username: e.username.clone(),
        status,
        tone,
    }
}

fn level(
    prefix: &[String],
    groups: &[GroupSummary],
    entries: &[&EntrySummary],
    out: &mut Build,
) -> Vec<TreeNode> {
    let mut nodes = Vec::new();
    let mut subs: Vec<&GroupSummary> = groups
        .iter()
        .filter(|g| !g.is_trash && g.path.len() == prefix.len() + 1 && g.path.starts_with(prefix))
        .collect();
    subs.sort_by_key(|g| g.name.to_lowercase());
    for g in subs {
        let key = group_key(&g.path);
        let below = level(&g.path, groups, entries, out);
        out.rows.insert(
            key,
            Row::Group {
                path: g.path.clone(),
                name: g.name.clone(),
                count: g.total,
            },
        );
        if below.is_empty() {
            nodes.push(TreeNode::leaf(key));
        } else {
            nodes.push(TreeNode::branch(key));
            out.branches.push((key, below));
        }
    }
    let mut here: Vec<&&EntrySummary> = entries.iter().filter(|e| e.group == prefix).collect();
    here.sort_by_key(|e| e.title.to_lowercase());
    for e in here {
        let key = entry_key(e.id);
        out.rows.insert(key, entry_row(e, e.title.clone()));
        nodes.push(TreeNode::leaf(key));
    }
    nodes
}

pub struct VaultPage {
    root: Id<Container>,
    banner: Id<Container>,
    banner_text: Id<Label>,
    merge: Id<Button>,
    search: Id<SearchField>,
    new: Id<Button>,
    lock: Id<Button>,
    split: Id<SplitPane>,
    filters: Id<List>,
    tree: Id<VTree>,
    pub(super) health: HealthView,
    pub(super) task: Task,
    detail_parent: Id<Container>,
    pub(crate) worker: Worker,
    pub phase: Phase,
    pub opening_key_file: Option<PathBuf>,
    listing: Option<Listing>,
    filter_list: Vec<Filter>,
    filter: Filter,
    search_seq: u64,
    found: Option<Vec<Uuid>>,
    pub selected: Option<Uuid>,
    target_group: Vec<String>,
    sidebar: bool,
}

impl VaultPage {
    pub fn build(
        ui: &mut Ui,
        parent: Id<Container>,
        sidebar: bool,
        breach: bool,
        worker: Worker,
    ) -> VaultPage {
        let m = ui.theme().metrics;
        let root = ui.add(
            parent,
            Container::new(),
            Layout::column()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Stretch)
                .grow(1.0),
        );
        let bar = ui.add(
            root,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        let search = ui.add(
            bar,
            SearchField::new().placeholder("Search vault..."),
            Layout::default().grow(1.0),
        );
        let new = ui.add(
            bar,
            Button::icon("list-add-symbolic;list-add")
                .caption("New")
                .style(ButtonStyle::Primary)
                .tooltip("New item"),
            Layout::default(),
        );
        let lock = ui.add(
            bar,
            Button::icon("system-lock-screen-symbolic;changes-prevent-symbolic")
                .caption("Lock")
                .tooltip("Lock the vault"),
            Layout::default(),
        );
        let banner = ui.add(
            root,
            Container::with_background(),
            Layout::row()
                .gap(Space::Sm)
                .pad(Space::Sm)
                .align(Align::Center),
        );
        let banner_text = ui.add(
            banner,
            Label::new("").wrap(true),
            Layout::default().grow(1.0),
        );
        let merge = ui.add(banner, Button::new("Merge"), Layout::default());
        ui.set_hidden(banner, true);
        let task = Task::build(ui, root);
        let split = ui.add(
            root,
            SplitPane::side(&m).collapsed(!sidebar),
            Layout::default().grow(1.0),
        );
        let filters = ui.add(
            split,
            List::new(vec![ListRow::new("All items")]),
            Layout::default(),
        );
        let inner = ui.add(
            split,
            SplitPane::new(Direction::Row)
                .fixed(Pane::Second)
                .position(m.dialog_normal)
                .min(m.pane_min_w, m.pane_min_w),
            Layout::default(),
        );
        let menu = Menu::new(vec![
            MenuItem::new("Copy &password", Command::CopySecret),
            MenuItem::new("Copy &username", Command::CopyUsername),
            MenuItem::new("Copy one-&time code", Command::VaultCopyTotp),
            MenuItem::new("Open &website", Command::VaultOpenUrl),
            MenuItem::separator(),
            MenuItem::new("&Edit", Command::VaultEdit),
            MenuItem::new("&Favourite", Command::VaultFavourite),
            MenuItem::new("&Move to\u{2026}", Command::VaultMove),
            MenuItem::new("&History", Command::VaultHistory),
            MenuItem::separator(),
            MenuItem::new("New &folder", Command::VaultNewGroup),
            MenuItem::new("&Rename folder", Command::VaultRenameGroup),
            MenuItem::separator(),
            MenuItem::new("&Restore from trash", Command::VaultRestore),
            MenuItem::new("&Delete", Command::Delete),
        ]);
        let middle = ui.add(
            inner,
            Container::new(),
            Layout::column().align(Align::Stretch),
        );
        let tree = ui.add(
            middle,
            Table::new(
                vec![
                    Column::new("Name").width(ColumnWidth::Fr(1.0)),
                    Column::new("Username").chars(18.0),
                    Column::new("Status").chars(11.0),
                ],
                TreeData::new(Rows::default()),
            )
            .multi(true)
            .drag_source(true)
            .with_sort(0, SortDir::Asc)
            .with_context_menu(menu),
            Layout::default().grow(1.0),
        );
        let health = HealthView::build(ui, middle, breach);
        let detail_parent = ui.add(
            inner,
            Container::new(),
            Layout::column().align(Align::Stretch),
        );
        ui.accept_drops(tree, &[super::groups::MIME]);
        ui.accept_drop_actions(tree, super::groups::MOVE, rot_ui::DragAction::Move);
        ui.set_hidden(root, true);
        VaultPage {
            root,
            banner,
            banner_text,
            merge,
            search,
            new,
            lock,
            split,
            filters,
            tree,
            health,
            task,
            detail_parent,
            worker,
            phase: Phase::Locked,
            opening_key_file: None,
            listing: None,
            filter_list: vec![Filter::All],
            filter: Filter::All,
            search_seq: 0,
            found: None,
            selected: None,
            target_group: Vec::new(),
            sidebar,
        }
    }

    pub fn tree(&self) -> Id<VTree> {
        self.tree
    }

    pub fn detail_parent(&self) -> Id<Container> {
        self.detail_parent
    }

    pub fn listing(&self) -> Option<&Listing> {
        self.listing.as_ref()
    }

    fn searching(&self) -> bool {
        self.found.is_some()
    }

    fn visible(&self) -> Vec<&EntrySummary> {
        let Some(l) = &self.listing else {
            return Vec::new();
        };
        let accepted = |e: &&EntrySummary| self.filter.accepts(e);
        match &self.found {
            Some(ids) => ids
                .iter()
                .filter_map(|id| l.entries.iter().find(|e| e.id == *id))
                .filter(accepted)
                .collect(),
            None => {
                let mut v: Vec<&EntrySummary> = l.entries.iter().filter(accepted).collect();
                v.sort_by_key(|e| e.path.to_lowercase());
                v
            }
        }
    }

    pub fn summary_of(&self, id: Uuid) -> Option<&EntrySummary> {
        self.listing()?.entries.iter().find(|e| e.id == id)
    }

    pub fn in_trash(&self) -> bool {
        self.filter == Filter::Trash
    }
}

impl Secrets {
    pub(crate) fn vault_send(&mut self, ui: &mut Ui, req: Req) {
        if !self.vault.worker.send(req) {
            self.problem(ui, "The vault worker is not running.");
        }
    }

    pub(crate) fn vault_focus(&mut self, ui: &mut Ui) {
        if self.vault.phase == Phase::Open {
            ui.set_focus(Some(self.vault.tree.id()));
        } else {
            self.unlock_focus(ui);
        }
    }

    pub(crate) fn vault_focus_search(&mut self, ui: &mut Ui) {
        if self.vault.phase == Phase::Open {
            ui.set_focus(Some(self.vault.search.id()));
        }
    }

    pub(crate) fn vault_sync(&mut self, ui: &mut Ui) {
        if self.vault.phase == Phase::Open && !self.editor_active() {
            self.vault_send(ui, Req::Sync);
        }
    }

    pub(crate) fn vault_message(&mut self, ui: &mut Ui, m: Msg) {
        match m {
            Msg::Opened {
                how,
                listing,
                agent_failed,
            } => self.vault_opened(ui, how, *listing, &agent_failed),
            Msg::Locked => self.vault_lock(ui, "Locked.", false),
            Msg::QuickForgotten => self.unlock_quick_offer(ui),
            Msg::OpenFailed(text) => {
                self.vault.phase = Phase::Locked;
                self.unlock_failed(ui, &text);
            }
            _ if self.vault.phase != Phase::Open => {}
            Msg::Changed(listing) => self.vault_apply(ui, *listing, None),
            Msg::Listing {
                listing,
                select,
                note,
            } => {
                self.vault_apply(ui, *listing, select);
                match note {
                    Some(Note { text, urgent: true }) => self.problem(ui, text),
                    Some(Note { text, .. }) => self.say(ui, text),
                    None => self.clear_status(ui),
                }
                self.editor_saved(ui);
                self.health_refresh(ui);
            }
            Msg::Health { listing, report } => {
                self.vault_apply(ui, *listing, None);
                self.health_done(ui, &report);
            }
            Msg::Progress { done, total } => self.vault.task.progress(ui, done, total),
            Msg::Imported { listing, report } => {
                self.vault.task.finish(ui);
                self.vault_apply(ui, *listing, None);
                self.import_summary(ui, &report);
                self.health_refresh(ui);
            }
            Msg::GeneratorHistory(items) => self.generator_with_history(ui, items),
            Msg::KeyVerified => {
                self.clear_status(ui);
                self.change_key_verified(ui);
            }
            Msg::KeyRejected(text) => {
                self.clear_status(ui);
                self.change_key_rejected(ui, &text);
            }
            Msg::Ssh(view) => self.keys_vault_loaded(ui, *view),
            Msg::AutoTyping => ui.minimize(),
            Msg::Searched { seq, ids } => {
                if seq == self.vault.search_seq {
                    self.vault.found = Some(ids);
                    self.vault_rebuild(ui);
                }
            }
            Msg::Detail(Some(d)) => {
                if self.vault.selected == Some(d.summary.id) {
                    self.detail_show(ui, *d);
                }
            }
            Msg::Detail(None) => self.detail_clear(ui),
            Msg::Draft(Some(d)) => self.editor_fill(ui, *d),
            Msg::Draft(None) => self.problem(ui, "That item no longer exists."),
            Msg::Revealed {
                id,
                field,
                then,
                secret,
            } => self.detail_revealed(ui, id, &field, then, secret),
            Msg::Totp(id, code) => self.detail_totp(ui, id, code),
            Msg::Failed(text) => {
                self.vault.task.finish(ui);
                self.health_finished(ui);
                self.editor_failed(ui);
                if text.is_empty() {
                    self.clear_status(ui);
                } else {
                    self.problem(ui, text);
                }
            }
            Msg::Revision(draft) => match draft {
                Some(d) => self.history_show(ui, *d),
                None => self.problem(ui, "That version no longer exists."),
            },
            Msg::Settings(view) => self.settings_loaded(ui, *view),
            Msg::AttachmentReady(path) => self.attachments_ready(ui, &path),
            Msg::Note(text) => self.say(ui, text),
            Msg::Unchanged => {}
        }
    }

    fn vault_opened(&mut self, ui: &mut Ui, how: How, listing: Listing, agent_failed: &[String]) {
        self.vault.phase = Phase::Open;
        let path = listing.info.path.display().to_string();
        let key = self
            .vault
            .opening_key_file
            .take()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.unlock_remember(&path, &key);
        self.unlock_hide(ui);
        ui.set_hidden(self.vault.root, false);
        self.vault_apply(ui, listing, None);
        let name = self
            .vault
            .listing
            .as_ref()
            .map(|l| l.info.name.clone())
            .unwrap_or_default();
        match how {
            How::Created => self.say(ui, format!("Created {name}.")),
            How::Unlocked => self.say(ui, format!("Unlocked {name}.")),
            How::Resumed => {}
        }
        if let Some((first, rest)) = agent_failed.split_first() {
            let more = if rest.is_empty() {
                String::new()
            } else {
                format!(
                    " {} more could not be loaded either; see Keys.",
                    rot_core::fmt::count(rest.len(), "key", "keys")
                )
            };
            self.problem(ui, format!("SSH agent: {first}.{more}"));
        }
        self.health_refresh(ui);
        if self.page == Page::Keys {
            self.keys_vault_request(ui);
        }
        if self.page == Page::Vault {
            ui.set_focus(Some(self.vault.search.id()));
        }
    }

    fn vault_apply(&mut self, ui: &mut Ui, listing: Listing, select: Option<Uuid>) {
        let tags: Vec<String> = {
            let mut t: Vec<String> = listing
                .entries
                .iter()
                .filter(|e| !e.in_trash)
                .flat_map(|e| e.tags.iter().cloned())
                .collect();
            t.sort_by_key(|s| s.to_lowercase());
            t.dedup();
            t
        };
        let (path, name) = (
            listing.info.path.display().to_string(),
            listing.info.name.clone(),
        );
        self.unlock_named(&path, &name);
        let conflicts = listing.conflicts.len();
        let summary = format!(
            "{} \u{b7} {}",
            listing.info.name,
            rot_core::fmt::count(listing.info.entries, "item", "items")
        );
        self.vault.listing = Some(listing);
        let mut filters = vec![
            Filter::All,
            Filter::Favourites,
            Filter::Watchtower,
            Filter::Expiring,
            Filter::Trash,
        ];
        filters.extend(tags.iter().cloned().map(Filter::Tag));
        if !filters.contains(&self.vault.filter) {
            self.vault.filter = Filter::All;
        }
        self.vault.filter_list = filters;
        self.vault_rows(ui);
        self.editor_suggest(ui, tags);
        ui.update(self.vault.banner_text, |l| {
            l.set_text(format!(
                "{} of this vault from another device. Merge {} to keep every change.",
                rot_core::fmt::count(conflicts, "conflicting copy", "conflicting copies"),
                if conflicts == 1 { "it" } else { "them" }
            ))
        });
        ui.set_hidden(self.vault.banner, conflicts == 0);
        ui.update(self.status, |s| s.set_field("vault", summary));
        match select {
            Some(id) => {
                self.vault.filter = Filter::All;
                self.vault.found = None;
                ui.update(self.vault.search, |s| s.set_value(""));
                self.vault_rows(ui);
                self.vault_rebuild(ui);
                self.vault.selected = None;
                self.vault_select(ui, id);
            }
            None => {
                self.vault_rebuild(ui);
                if let Some(id) = self.vault.selected {
                    if self.vault.summary_of(id).is_some() {
                        self.vault_send(ui, Req::Detail(id));
                    } else {
                        self.vault.selected = None;
                        self.detail_clear(ui);
                    }
                }
            }
        }
    }

    fn vault_rows(&mut self, ui: &mut Ui) {
        let Some(l) = &self.vault.listing else {
            return;
        };
        let rows: Vec<ListRow> = self
            .vault
            .filter_list
            .iter()
            .map(|f| {
                let n = l.entries.iter().filter(|e| f.accepts(e)).count();
                let row = ListRow::new(f.label());
                if n > 0 || matches!(f, Filter::All) {
                    row.detail(n.to_string())
                } else {
                    row
                }
            })
            .collect();
        let at = self
            .vault
            .filter_list
            .iter()
            .position(|f| *f == self.vault.filter);
        ui.update(self.vault.filters, |list| {
            list.set_rows(rows) | list.set_value(at)
        });
    }

    fn vault_rebuild(&mut self, ui: &mut Ui) {
        let flat = self.vault.searching() || self.vault.filter != Filter::All;
        let mut out = Build {
            rows: HashMap::new(),
            roots: Vec::new(),
            branches: Vec::new(),
        };
        {
            let visible = self.vault.visible();
            if flat {
                for e in &visible {
                    let key = entry_key(e.id);
                    out.rows.insert(key, entry_row(e, e.path.clone()));
                    out.roots.push(TreeNode::leaf(key));
                }
            } else if let Some(l) = &self.vault.listing {
                out.roots = level(&[], &l.groups, &visible, &mut out);
                out.branches.reverse();
            }
        }
        let watch = self.vault.filter == Filter::Watchtower && !self.vault.searching();
        ui.set_hidden(self.vault.tree, watch);
        self.vault.health.set_visible(ui, watch);
        let keep: Vec<u64> = self
            .vault
            .selected
            .iter()
            .map(|id| entry_key(*id))
            .collect();
        ui.update(self.vault.tree, |t| {
            t.update(|m| {
                m.cells_mut().map = out.rows;
                m.set_roots(&out.roots);
                for (key, children) in &out.branches {
                    m.set_children(*key, children);
                }
                for (key, _) in &out.branches {
                    m.set_expanded_key(*key, true);
                }
            });
            t.select_keys(&keep);
            true
        });
        let note = if self.vault.searching() {
            Empty::new("Nothing matches that search.")
        } else if self.vault.filter == Filter::All {
            Empty::new("This vault is empty.").hint("Choose New to add your first item.")
        } else {
            Empty::new("Nothing here.")
        };
        ui.update(self.vault.tree, |t| t.set_empty(Some(note)));
    }

    pub(crate) fn vault_select(&mut self, ui: &mut Ui, id: Uuid) {
        let key = entry_key(id);
        ui.update(self.vault.tree, |t| t.select_keys(&[key]));
        self.vault_selected(ui, Some(id));
    }

    fn vault_selected(&mut self, ui: &mut Ui, id: Option<Uuid>) {
        if self.vault.selected == id {
            return;
        }
        self.vault.selected = id;
        match id {
            Some(id) => {
                self.detail_loading(ui);
                self.vault_send(ui, Req::Detail(id));
            }
            None => self.detail_clear(ui),
        }
    }

    fn vault_row_selected(&mut self, ui: &mut Ui, key: Option<u64>) {
        let found = key.and_then(|k| {
            ui.get(self.vault.tree).and_then(|t| {
                t.model().cells().map.get(&k).map(|r| match r {
                    Row::Entry { id, .. } => (Some(*id), Vec::new()),
                    Row::Group { path, .. } => (None, path.clone()),
                })
            })
        });
        match found {
            Some((Some(id), _)) => self.vault_selected(ui, Some(id)),
            Some((None, path)) => {
                self.vault.target_group = path;
                self.vault_selected(ui, None);
            }
            None => {
                let multiple = ui
                    .get(self.vault.tree)
                    .is_some_and(|t| t.selected_keys().len() > 1);
                if !multiple {
                    self.vault_selected(ui, None);
                }
            }
        }
    }

    pub(crate) fn vault_selection(&self, ui: &Ui) -> Vec<Uuid> {
        let Some(t) = ui.get(self.vault.tree) else {
            return Vec::new();
        };
        t.selected_keys()
            .iter()
            .filter_map(|k| match t.model().cells().map.get(k) {
                Some(Row::Entry { id, .. }) => Some(*id),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn vault_rows_selected(&self, ui: &Ui) -> (Vec<Uuid>, Vec<Vec<String>>) {
        let mut ids = Vec::new();
        let mut groups = Vec::new();
        if let Some(t) = ui.get(self.vault.tree) {
            for k in t.selected_keys() {
                match t.model().cells().row(k) {
                    Some(Row::Entry { id, .. }) => ids.push(*id),
                    Some(Row::Group { path, .. }) => groups.push(path.clone()),
                    None => {}
                }
            }
        }
        (ids, groups)
    }

    pub(crate) fn vault_row_at(&self, ui: &Ui, key: u64) -> Option<(Option<Uuid>, Vec<String>)> {
        match ui.get(self.vault.tree)?.model().cells().row(key)? {
            Row::Entry { id, .. } => Some((Some(*id), Vec::new())),
            Row::Group { path, .. } => Some((None, path.clone())),
        }
    }

    pub(crate) fn vault_tree_mode(&self) -> bool {
        !self.vault.searching() && self.vault.filter == Filter::All
    }

    pub(crate) fn vault_ready(&mut self, ui: &mut Ui) -> bool {
        let open = self.vault.phase == Phase::Open;
        if !open {
            self.say(ui, "Unlock a vault first.");
        }
        open
    }

    pub(crate) fn vault_new(&mut self, ui: &mut Ui) {
        if !self.vault_ready(ui) {
            return;
        }
        let group = self.vault.target_group.clone();
        self.editor_new(ui, group);
    }

    pub(crate) fn vault_delete(&mut self, ui: &mut Ui) {
        let ids = self.vault_selection(ui);
        if ids.is_empty() {
            self.groups_delete(ui);
            return;
        }
        let permanent = self.vault.in_trash();
        if !permanent && !self.config.secrets.confirm_delete {
            self.vault_recycle(ui, ids);
            return;
        }
        let count = rot_core::fmt::count(ids.len(), "item", "items");
        let (title, text, ok) = if permanent {
            (
                "Delete permanently",
                format!("Delete {count} for good? This cannot be undone."),
                "Delete",
            )
        } else {
            (
                "Move to Trash",
                format!("Move {count} to the Trash? You can restore them later."),
                "Move to Trash",
            )
        };
        let mut m = MessageDialog::confirm(title, text, ok);
        if permanent {
            m = m.destructive();
        }
        for id in ids.iter().take(8) {
            if let Some(e) = self.vault.summary_of(*id) {
                m = m.change(e.path.clone());
            }
        }
        self.open(ui, m.spec(), Pending::DeleteEntries(ids));
    }

    pub(crate) fn vault_recycle(&mut self, ui: &mut Ui, ids: Vec<Uuid>) {
        let edit = if self.vault.in_trash() {
            Edit::Purge(ids)
        } else {
            Edit::Recycle(ids)
        };
        self.vault.selected = None;
        self.detail_clear(ui);
        self.vault_send(ui, Req::apply(vec![edit], None));
    }

    pub(crate) fn vault_restore(&mut self, ui: &mut Ui) {
        let ids = self.vault_selection(ui);
        if ids.is_empty() || !self.vault.in_trash() {
            self.say(ui, "Select items in the Trash to restore them.");
            return;
        }
        self.vault.selected = None;
        self.detail_clear(ui);
        let edits = ids.into_iter().map(Edit::Restore).collect();
        self.vault_send(ui, Req::apply(edits, None));
    }

    pub(crate) fn vault_lock(&mut self, ui: &mut Ui, why: &str, forget: bool) {
        if self.vault.phase == Phase::Locked {
            return;
        }
        self.vault.phase = Phase::Locked;
        self.vault_send(ui, Req::Lock { forget });
        self.vault.task.cancel(ui);
        self.vault.task.finish(ui);
        self.vault.health.reset(ui);
        self.keys_vault_clear(ui);
        self.editor_hide(ui);
        self.detail_clear(ui);
        self.vault.selected = None;
        self.vault.found = None;
        self.vault.listing = None;
        self.vault.filter = Filter::All;
        self.vault.target_group.clear();
        ui.update(self.vault.search, |s| s.set_value(""));
        ui.update(self.vault.tree, |t| {
            t.update(|m| {
                m.cells_mut().map.clear();
                m.set_roots(&[]);
            })
        });
        ui.update(self.status, |s| s.set_field("vault", ""));
        ui.set_hidden(self.vault.root, true);
        if self.config.lock.clear_clipboard {
            self.clear_clip(ui);
        }
        self.unlock_show(ui);
        if self.page == Page::Vault {
            self.unlock_focus(ui);
        }
        if !why.is_empty() {
            self.say(ui, why);
        }
    }

    pub(crate) fn vault_set_sidebar(&mut self, ui: &mut Ui, on: bool) {
        self.vault.sidebar = on;
        ui.update(self.vault.split, |s| s.set_collapsed(!on));
        ui.update(self.menu, |m| {
            m.set_checked(Command::VaultSidebar.name(), on)
        });
    }

    pub(crate) fn vault_toggle_sidebar(&mut self, ui: &mut Ui) {
        let on = !self.vault.sidebar;
        self.vault_set_sidebar(ui, on);
        if let Err(e) = self
            .component
            .set_value("view.sidebar", toml::Value::Boolean(on))
        {
            self.problem(ui, format!("{e:#}"));
        }
    }

    pub(crate) fn vault_merge(&mut self, ui: &mut Ui) {
        self.say(ui, "Merging\u{2026}");
        self.vault_send(ui, Req::MergeConflicts);
    }

    pub(crate) fn vault_folders(&self) -> Vec<Vec<String>> {
        let Some(l) = self.vault.listing() else {
            return Vec::new();
        };
        let trash: Vec<&Vec<String>> = l
            .groups
            .iter()
            .filter(|g| g.is_trash)
            .map(|g| &g.path)
            .collect();
        let mut found: Vec<Vec<String>> = l
            .groups
            .iter()
            .filter(|g| !trash.iter().any(|t| g.path.starts_with(t.as_slice())))
            .map(|g| g.path.clone())
            .collect();
        found.sort_by_key(|p| p.join("/").to_lowercase());
        found
    }

    pub(crate) fn vault_search_changed(&mut self, ui: &mut Ui) {
        let query = ui
            .get(self.vault.search)
            .map(|s| s.value().trim().to_string())
            .unwrap_or_default();
        self.vault.search_seq += 1;
        if query.is_empty() {
            self.vault.found = None;
            self.vault_rebuild(ui);
        } else {
            let seq = self.vault.search_seq;
            self.vault_send(ui, Req::Search { seq, query });
        }
    }

    pub(crate) fn vault_event(&mut self, ui: &mut Ui, e: Event) -> Option<Event> {
        let e = self.health_event(ui, e)?;
        match e {
            Event::Clicked(w) if w == self.vault.task.cancel_id() => {
                self.vault.task.cancel(ui);
                None
            }
            Event::Changed(w) if w == self.vault.search.id() => {
                self.vault_search_changed(ui);
                None
            }
            Event::SelectionChanged(w, i) if w == self.vault.filters.id() => {
                if let Some(f) = self.vault.filter_list.get(i).cloned() {
                    if f == Filter::Watchtower {
                        self.vault.selected = None;
                        self.detail_clear(ui);
                    }
                    self.vault.filter = f;
                    self.vault_rebuild(ui);
                }
                None
            }
            Event::RowSelected(w, key) if w == self.vault.tree.id() => {
                self.vault_row_selected(ui, key);
                None
            }
            Event::RowActivated(w, key) if w == self.vault.tree.id() => {
                let is_entry = ui.get(self.vault.tree).is_some_and(|t| {
                    matches!(t.model().cells().map.get(&key), Some(Row::Entry { .. }))
                });
                if is_entry {
                    self.detail_copy_password(ui);
                }
                None
            }
            Event::DragStarted(w, _) if w == self.vault.tree.id() => {
                self.groups_drag_started(ui);
                None
            }
            Event::DragOver(w, at, _) if w == self.vault.tree.id() => {
                self.groups_drag_over(ui, at);
                None
            }
            Event::DragLeave(w) if w == self.vault.tree.id() => {
                self.groups_drag_left(ui);
                None
            }
            Event::DragEnded(w, _) if w == self.vault.tree.id() => {
                self.groups_drag_left(ui);
                None
            }
            Event::Dropped(w, _, info) if w == self.vault.tree.id() => {
                self.groups_dropped(ui, info.at);
                None
            }
            Event::Clicked(w) if w == self.vault.new.id() => {
                self.vault_new(ui);
                None
            }
            Event::Clicked(w) if w == self.vault.lock.id() => {
                self.vault_lock(ui, "Locked.", false);
                None
            }
            Event::Clicked(w) if w == self.vault.merge.id() => {
                self.vault_merge(ui);
                None
            }
            other => Some(other),
        }
    }

    pub(crate) fn vault_set_enabled(&mut self, ui: &mut Ui, enabled: bool) {
        let ids: [WidgetId; 4] = [
            self.vault.search.id(),
            self.vault.filters.id(),
            self.vault.tree.id(),
            self.vault.new.id(),
        ];
        for id in ids {
            ui.set_disabled(id, !enabled);
        }
    }
}
