mod attachments;
mod autotype;
mod create;
mod detail;
mod drops;
mod editor;
mod groups;
mod health;
mod history;
mod import_export;
mod keyform;
pub mod keyring;
pub mod keys;
mod lock;
mod state;
mod task;
mod totp_setup;
mod unlock;
mod vault_page;
mod vault_settings;
mod worker;

use std::path::PathBuf;
use std::time::Instant;

use rot_core::config::{LayerTexts, Loaded};
use rot_desktop::session::SessionEvent;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, ClipData, Container, DialogId, DialogResult, Event, Id, JobFailed, Layout,
    MESSAGE_CONFIRM, MenuItem, MenuSpec, Message, Space, StatusBar, Tone, Ui, Waker,
};
use rot_vault::Uuid;
use rot_vault::edit::VaultSettings;
use rot_vault::interchange::Format;

use self::detail::Detail;
use self::editor::Editor;
use self::groups::Groups;
use self::keyring::Keyring;
use self::keys::{KeysPage, Work};
use self::lock::IDLE_TICK;
use self::unlock::Unlock;
use self::vault_page::VaultPage;
use self::vault_settings::{SettingsState, Want};
use crate::clip;
use crate::config::Config;
use crate::gen_dialog;

const STATUS_SECS: u64 = 6;
const PROBLEM_SECS: u64 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Vault,
    Keyring,
    Keys,
}

impl Page {
    fn from_name(name: &str) -> Page {
        match name {
            "keyring" => Page::Keyring,
            "keys" => Page::Keys,
            _ => Page::Vault,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    Copy,
    Keyring,
    Editor,
}

pub enum Pending {
    NewItem(Vec<String>),
    NewKeyring,
    Rename(String),
    DeleteItems(Vec<String>),
    DeleteKeyring(String),
    Generator(Fill),
    CreateVault,
    OpenVault,
    DeleteEntries(Vec<Uuid>),
    NewGroup(Vec<String>),
    RenameGroup(Vec<String>),
    DeleteGroups(Vec<Vec<String>>),
    EmptyTrash,
    MoveItems {
        ids: Vec<Uuid>,
        groups: Vec<Vec<String>>,
        folders: Vec<Vec<String>>,
    },
    History(Uuid),
    DeleteVersion(Uuid, usize),
    Revision(Box<history::Shown>),
    AttachmentSave {
        id: Uuid,
        name: String,
    },
    EditorFiles,
    TotpSetup,
    DiscardEditor,
    Settings(Box<worker::SettingsView>),
    CurrentKey(Box<VaultSettings>),
    ChangeKey(Box<VaultSettings>),
    ImportPick,
    ImportOptions(PathBuf),
    ImportMapping {
        path: PathBuf,
        into: Vec<String>,
    },
    ExportOptions,
    ExportPick(Format),
    SshImport,
    SshGenerate,
    GpgGenerate,
    SshAgent(PathBuf),
    GpgImport,
    GpgExport(String),
    DeleteSsh(PathBuf),
    DeleteGpg(String),
}

pub enum Local {
    ClearClip(u64),
    HideKeyring(u64),
    HideField(u64),
    TotpWarn(u64),
    TotpDue(u64),
    Idle,
    StatusExpired(u64),
    ForceQuit,
    Session(SessionEvent),
}

pub struct Secrets {
    pub(crate) waker: Option<Waker>,
    pub(crate) config: Config,
    pub(crate) component: Component,
    pub(crate) menu: Id<rot_ui::MenuBar>,
    preferences: Option<Option<String>>,
    pub(crate) status: Id<StatusBar>,
    pages: [Id<Container>; 3],
    pub(crate) page: Page,
    pub(crate) kr: Keyring,
    pub(crate) keys: KeysPage,
    pub(crate) unlock: Unlock,
    pub(crate) vault: VaultPage,
    pub(crate) detail: Detail,
    pub(crate) editor: Editor,
    pub(crate) groups: Groups,
    pub(crate) settings: SettingsState,
    pub(crate) state: state::State,
    pub(crate) activity: Instant,
    clip: Option<ClipData>,
    clip_token: u64,
    status_token: u64,
    pub(crate) tags: Vec<(DialogId, Pending)>,
    gen_fill: Option<Fill>,
    initial: Option<PathBuf>,
}

const ABOUT: rot_ui::About = rot_ui::about!("Secrets", "dialog-password");

fn menu_bar(sidebar: bool) -> rot_ui::MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        zoom: false,
        fullscreen: false,
        file: vec![
            MenuItem::new("New item", "new_item"),
            MenuItem::new("New folder", "vault.new_group"),
            MenuItem::separator(),
            MenuItem::new("Save changes", "save"),
            MenuItem::new("Revert changes", "revert"),
            MenuItem::separator(),
            MenuItem::new("Create a vault\u{2026}", "vault.create"),
            MenuItem::new("Open a vault\u{2026}", "vault.open"),
            MenuItem::separator(),
            MenuItem::new("Import\u{2026}", "vault.import"),
            MenuItem::new("Import a pass store\u{2026}", "vault.import_pass"),
            MenuItem::new("Export\u{2026}", "vault.export"),
        ],
        edit: vec![
            MenuItem::new("Copy password", "copy_secret"),
            MenuItem::new("Copy username", "copy_username"),
            MenuItem::new("Copy one-time code", "vault.copy_totp"),
            MenuItem::new("Open website", "vault.open_url"),
            MenuItem::new("Show or hide password", "reveal"),
            MenuItem::separator(),
            MenuItem::new("Edit", "vault.edit"),
            MenuItem::new("Favourite", "vault.favourite"),
            MenuItem::new("History", "vault.history"),
            MenuItem::new("Move to\u{2026}", "vault.move"),
            MenuItem::new("Rename folder", "vault.rename_group"),
            MenuItem::new("Restore from trash", "vault.restore"),
            MenuItem::new("Delete", "delete"),
            MenuItem::separator(),
            MenuItem::new("Find", "find"),
        ],
        view: vec![
            MenuItem::new("Vault", "page.vault"),
            MenuItem::new("Keyrings", "page.keyring"),
            MenuItem::new("Keys", "page.keys"),
            MenuItem::separator(),
            MenuItem::new("Sidebar", "vault.sidebar").checkable(sidebar),
            MenuItem::new("Refresh", "refresh"),
        ],
        menus: vec![
            (
                "Vault".into(),
                vec![
                    MenuItem::new("Lock", "lock_all"),
                    MenuItem::new("Password generator", "generate"),
                    MenuItem::new("Type into previous window", "vault.autotype"),
                    MenuItem::separator(),
                    MenuItem::new("Vault settings\u{2026}", "vault.settings"),
                    MenuItem::new("Change master key\u{2026}", "vault.change_key"),
                    MenuItem::new("Empty trash\u{2026}", "vault.empty_trash"),
                ],
            ),
            (
                "Keyring".into(),
                vec![
                    MenuItem::new("New item", "keyring.new_item"),
                    MenuItem::new("New keyring", "keyring.new"),
                    MenuItem::separator(),
                    MenuItem::new("Lock or unlock", "keyring.lock"),
                    MenuItem::new("Rename", "keyring.rename"),
                    MenuItem::new("Make default", "keyring.default"),
                    MenuItem::new("Delete keyring", "keyring.delete"),
                ],
            ),
            (
                "Keys".into(),
                vec![
                    MenuItem::new("Generate key", "key.generate"),
                    MenuItem::new("Import key", "key.import"),
                    MenuItem::new("Copy public key", "key.copy"),
                    MenuItem::new("Export public key", "key.export"),
                    MenuItem::new("Add key to agent", "key.agent"),
                    MenuItem::new("Remove key from agent", "key.agent_remove"),
                    MenuItem::new("Delete key", "key.delete"),
                ],
            ),
        ],
        help: Vec::new(),
        close: None,
        toolbar: None,
    })
}

fn page_layout() -> Layout {
    Layout::column()
        .gap(Space::Sm)
        .pad(Space::Sm)
        .align(Align::Stretch)
        .grow(1.0)
}

impl Secrets {
    pub fn build(
        ui: &mut Ui,
        loaded: Loaded<Config>,
        component: Component,
        preferences: Option<Option<String>>,
        initial: Option<PathBuf>,
    ) -> Secrets {
        let root = ui.root();
        ui.set_layout(root, Layout::column().align(Align::Stretch));
        let menu = ui.add(root, menu_bar(loaded.value.view.sidebar), Layout::default());
        let vault_page = ui.add(
            root,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        let keyring_page = ui.add(root, Container::new(), page_layout());
        let keys_page = ui.add(root, Container::new(), page_layout());
        let status = ui.add(root, StatusBar::new(), Layout::default());
        let problem = problem_line(&loaded.problems);
        let config = loaded.value;
        let page = Page::from_name(&config.view.start_page);
        let unlock = Unlock::build(ui, vault_page);
        let vault = VaultPage::build(ui, vault_page, config.view.sidebar, config.health.pwned);
        let detail = Detail::build(ui, vault.detail_parent());
        let editor = Editor::build(ui, vault.detail_parent());
        let kr = Keyring::build(ui, keyring_page);
        let keys = KeysPage::build(ui, keys_page);
        let mut s = Secrets {
            waker: None,
            config,
            component,
            menu,
            preferences,
            status,
            pages: [vault_page, keyring_page, keys_page],
            page,
            kr,
            keys,
            unlock,
            vault,
            detail,
            editor,
            groups: Groups::default(),
            settings: SettingsState::default(),
            state: state::load(),
            activity: Instant::now(),
            clip: None,
            clip_token: 0,
            status_token: 0,
            tags: Vec::new(),
            gen_fill: None,
            initial,
        };
        s.bind_keys(ui);
        s.drops_accept(ui);
        if let Some(p) = problem {
            s.problem(ui, p);
        }
        s.unlock_show(ui);
        s.detail_clear(ui);
        s.editor_hide(ui);
        s.goto(ui, page);
        s
    }

    pub(crate) fn say(&mut self, ui: &mut Ui, t: impl Into<String>) {
        let t = t.into().split_whitespace().collect::<Vec<_>>().join(" ");
        ui.update(self.status, |s| s.set_message(t, Tone::Normal));
        self.status_expires(STATUS_SECS);
    }

    pub(crate) fn status_clear(&mut self, ui: &mut Ui) {
        self.status_token += 1;
        ui.update(self.status, |s| s.clear_message());
    }

    pub(crate) fn problem(&mut self, ui: &mut Ui, t: impl Into<String>) {
        let t = t.into();
        ui.update(self.status, |s| s.set_message(t, Tone::Urgent));
        self.status_expires(PROBLEM_SECS);
    }

    fn status_expires(&mut self, secs: u64) {
        self.status_token += 1;
        if let Some(w) = &self.waker {
            w.send_after(
                std::time::Duration::from_secs(secs),
                Local::StatusExpired(self.status_token),
            );
        }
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

    pub(crate) fn goto(&mut self, ui: &mut Ui, page: Page) {
        self.page = page;
        for (i, id) in self.pages.iter().enumerate() {
            let shown = matches!(
                (i, page),
                (0, Page::Vault) | (1, Page::Keyring) | (2, Page::Keys)
            );
            ui.set_hidden(*id, !shown);
        }
        ui.update(self.menu, |b| {
            let mut changed = false;
            for (title, own) in [
                ("Vault", Page::Vault),
                ("Keyring", Page::Keyring),
                ("Keys", Page::Keys),
            ] {
                changed |= b.set_menu_visible(title, page == own);
            }
            changed
        });
        match page {
            Page::Vault => self.vault_focus(ui),
            Page::Keyring => ui.set_focus(Some(self.kr.items_id())),
            Page::Keys => self.keys_shown(ui),
        }
    }

    pub(crate) fn copy_plain(&mut self, ui: &mut Ui, text: String, what: &str) {
        let text = zeroize::Zeroizing::new(text);
        match clip::text(&text, false) {
            Ok(data) => {
                ui.set_clipboard(data);
                self.say(ui, format!("Copied {what}."));
            }
            Err(e) => self.problem(ui, format!("Cannot copy {what}: {e}")),
        }
    }

    pub(crate) fn copy_secret_text(&mut self, ui: &mut Ui, text: &str, what: &str) {
        self.clear_clip(ui);
        let data = match clip::text(text, true) {
            Ok(data) => data,
            Err(e) => {
                self.problem(ui, format!("Cannot copy {what}: {e}"));
                return;
            }
        };
        ui.set_clipboard(data.clone());
        self.clip = Some(data);
        self.clip_token += 1;
        let secs = u64::from(self.config.secrets.clear_seconds);
        if secs > 0 {
            if let Some(w) = &self.waker {
                w.send_after(
                    std::time::Duration::from_secs(secs),
                    Local::ClearClip(self.clip_token),
                );
            }
            self.say(
                ui,
                format!("Copied {what}. The clipboard is cleared in {secs} s."),
            );
        } else {
            self.say(ui, format!("Copied {what}."));
        }
    }

    pub(crate) fn clear_clip(&mut self, ui: &mut Ui) {
        if let Some(d) = self.clip.take() {
            ui.clear_clipboard_if(d);
        }
    }

    fn find(&mut self, ui: &mut Ui) {
        match self.page {
            Page::Vault => self.vault_focus_search(ui),
            Page::Keyring => ui.set_focus(Some(self.kr.search_id())),
            Page::Keys => {}
        }
    }

    fn generator(&mut self, ui: &mut Ui, fill: Fill) {
        if self.vault.phase == vault_page::Phase::Open && self.config.generator.history > 0 {
            self.gen_fill = Some(fill);
            self.vault_send(ui, worker::Req::GeneratorHistory);
        } else {
            self.generator_open(ui, fill, None);
        }
    }

    pub(crate) fn generator_with_history(
        &mut self,
        ui: &mut Ui,
        items: Vec<rot_vault::genhistory::Item>,
    ) {
        if let Some(fill) = self.gen_fill.take() {
            self.generator_open(ui, fill, Some(items));
        }
    }

    fn generator_open(
        &mut self,
        ui: &mut Ui,
        fill: Fill,
        history: Option<Vec<rot_vault::genhistory::Item>>,
    ) {
        let presets = rot_vault::generate::presets_from_config(&self.config.generator.presets);
        let selected = rot_vault::generate::default_index(&presets);
        let accept = if fill == Fill::Copy { "Copy" } else { "Use" };
        let spec =
            gen_dialog::generator(self.component.clone(), presets, selected, accept, history);
        self.open(ui, spec, Pending::Generator(fill));
    }

    fn generator_remember(&mut self, ui: &mut Ui, text: &str, r: &DialogResult) {
        let cap = self.config.generator.history as usize;
        if cap == 0 || self.vault.phase != vault_page::Phase::Open {
            return;
        }
        let item = rot_vault::genhistory::Item {
            secret: rot_sys::secret::Secret::new(text.to_string()),
            bits: r.number(gen_dialog::BITS).unwrap_or(0.0),
            preset: r.text(gen_dialog::PRESET).unwrap_or_default().to_string(),
            at: rot_core::fmt::now(),
        };
        self.vault_send(ui, worker::Req::GeneratorPush { item, cap });
    }

    fn command(&mut self, ui: &mut Ui, c: &str) {
        let vault = self.page == Page::Vault;
        match c {
            "quit" | "close" => self.quit(ui),
            c if self.component.handle_help(ui, self.menu, &ABOUT, c) => {}
            "preferences" => {
                if let Some(e) = self.component.open_preferences(ui, None) {
                    self.problem(ui, e);
                }
            }
            "find" => self.find(ui),
            "refresh" => {
                self.vault_sync(ui);
                self.kr_refresh(ui);
                self.keys_reload(ui);
            }
            "page.vault" => self.goto(ui, Page::Vault),
            "page.keyring" => self.goto(ui, Page::Keyring),
            "page.keys" => self.goto(ui, Page::Keys),
            "new_item" if vault => self.vault_new(ui),
            "new_item" | "keyring.new_item" => self.kr_new_item(ui),
            "keyring.new" => self.kr_new_keyring(ui),
            "keyring.lock" => self.kr_lock_toggle(ui),
            "keyring.rename" => self.kr_rename(ui),
            "keyring.default" => self.kr_make_default(ui),
            "keyring.delete" => self.kr_delete_keyring(ui),
            "delete" if vault => self.vault_delete(ui),
            "delete" => self.kr_delete(ui),
            "save" if vault => self.editor_save(ui),
            "save" => self.kr_save(ui),
            "revert" if vault => self.editor_cancel(ui),
            "revert" => self.kr_revert(ui),
            "copy_secret" if vault => self.detail_copy_password(ui),
            "copy_secret" => self.kr_copy_secret(ui),
            "copy_username" if vault => self.detail_copy_username(ui),
            "copy_username" => self.kr_copy_username(ui),
            "reveal" if vault => self.detail_toggle_password(ui),
            "reveal" => self.kr_toggle_reveal(ui),
            "generate" => self.generator(ui, Fill::Copy),
            "lock_all" => {
                self.vault_lock(ui, "Locked.");
                self.kr_lock_all(ui);
            }
            "vault.create" => self.create_open(ui),
            "vault.open" => self.unlock_pick_vault(ui),
            "vault.edit" => self.editor_edit(ui),
            "vault.restore" => self.vault_restore(ui),
            "vault.favourite" => self.detail_toggle_favourite(ui),
            "vault.copy_totp" => self.detail_copy_totp(ui),
            "vault.open_url" => self.detail_open_url(ui),
            "vault.sidebar" => self.vault_toggle_sidebar(ui),
            "vault.import" => self.import_pick(ui),
            "vault.import_pass" => self.import_folder(ui),
            "vault.new_group" => self.groups_new(ui),
            "vault.rename_group" => self.groups_rename(ui),
            "vault.move" => self.groups_move(ui),
            "vault.history" => self.history_open(ui),
            "vault.autotype" => self.autotype_selected(ui),
            "vault.empty_trash" => self.groups_empty_trash(ui),
            "vault.settings" => self.settings_request(ui, Want::Settings),
            "vault.change_key" => self.settings_request(ui, Want::Key),
            "vault.export" => self.export_options(ui),
            other => self.keys_command(ui, other),
        }
    }

    fn quit(&mut self, ui: &mut Ui) {
        self.clear_clip(ui);
        if self.config.lock.on_quit && self.kr_lock_for_quit(ui) {
            return;
        }
        ui.quit();
    }

    fn dialog_closed(&mut self, ui: &mut Ui, id: DialogId, mut r: DialogResult) {
        let Some(i) = self.tags.iter().position(|(d, _)| *d == id) else {
            return;
        };
        let (_, p) = self.tags.swap_remove(i);
        match p {
            Pending::Generator(fill) => {
                if r.bool(gen_dialog::CLEARED) == Some(true) {
                    self.vault_send(ui, worker::Req::GeneratorClear);
                }
                if let Some(old) = r.take_text(gen_dialog::HISTORY) {
                    let old = zeroize::Zeroizing::new(old);
                    self.copy_secret_text(ui, &old, "the password");
                } else if let Some(text) = r.take_text(gen_dialog::PASSWORD)
                    && (r.is(crate::dialogs::OK) || r.is(gen_dialog::COPY))
                {
                    let text = zeroize::Zeroizing::new(text);
                    self.generator_remember(ui, &text, &r);
                    if fill != Fill::Copy && r.is(crate::dialogs::OK) {
                        match fill {
                            Fill::Keyring => self.kr_fill_secret(ui, &text),
                            _ => {
                                let preset = r.text(gen_dialog::PRESET).unwrap_or_default();
                                self.editor_fill_password(ui, &text, Some(preset));
                            }
                        }
                    } else {
                        self.copy_secret_text(ui, &text, "the password");
                    }
                }
            }
            Pending::CreateVault => self.create_done(ui, &mut r),
            Pending::OpenVault => {
                if r.is(rot_ui::FILE_OK)
                    && let Some(path) = r.paths().into_iter().next()
                {
                    self.choose_vault(ui, path);
                }
            }
            Pending::DeleteEntries(ids) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.vault_recycle(ui, ids);
                }
            }
            Pending::NewGroup(parent) => self.groups_new_done(ui, parent, &r),
            Pending::RenameGroup(from) => self.groups_rename_done(ui, from, &r),
            Pending::DeleteGroups(groups) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.groups_delete_done(ui, groups);
                }
            }
            Pending::EmptyTrash => self.groups_empty_done(ui, &r),
            Pending::MoveItems {
                ids,
                groups,
                folders,
            } => self.groups_move_done(ui, ids, groups, &folders, &r),
            Pending::History(id) => self.history_done(ui, id, &r),
            Pending::DeleteVersion(id, index) => {
                if r.is(MESSAGE_CONFIRM) {
                    self.history_delete(ui, id, index);
                }
            }
            Pending::Revision(shown) => self.history_shown_done(ui, &shown, &r),
            Pending::AttachmentSave { id, name } => self.attachments_saved(ui, id, name, &r),
            Pending::EditorFiles => self.editor_files_picked(ui, &r),
            Pending::TotpSetup => self.totp_setup_done(ui, &mut r),
            Pending::DiscardEditor => self.editor_discard_answered(ui, r.is(MESSAGE_CONFIRM)),
            Pending::Settings(view) => self.settings_done(ui, *view, &r),
            Pending::CurrentKey(settings) => self.current_key_done(ui, settings, &mut r),
            Pending::ChangeKey(settings) => self.change_key_done(ui, *settings, &mut r),
            Pending::ImportPick => self.import_picked(ui, &r),
            Pending::ImportMapping { path, into } => self.import_mapped(ui, path, into, &r),
            Pending::ImportOptions(path) => self.import_run(ui, path, &mut r),
            Pending::ExportOptions => self.export_picked(ui, &mut r),
            Pending::ExportPick(format) => self.export_run(ui, format, &r),
            p @ (Pending::NewItem(_)
            | Pending::NewKeyring
            | Pending::Rename(_)
            | Pending::DeleteItems(_)
            | Pending::DeleteKeyring(_)) => self.kr_dialog(ui, p, r),
            other => self.keys_dialog(ui, other, r),
        }
    }

    fn on_event(&mut self, ui: &mut Ui, e: Event) {
        self.activity = Instant::now();
        match e {
            Event::CloseRequested => self.quit(ui),
            Event::Command(c) => self.command(ui, &c),
            Event::DialogClosed(id, r) => self.dialog_closed(ui, id, r),
            Event::WindowActive(true) => self.vault_sync(ui),
            Event::Dropped(w, data, _)
                if w == ui.root() || w == self.vault.detail_parent().id() =>
            {
                self.files_dropped(ui, w, &data)
            }
            other => {
                let Some(e) = self.unlock_event(ui, other) else {
                    return;
                };
                let Some(e) = self.vault_event(ui, e) else {
                    return;
                };
                let Some(e) = self.detail_event(ui, e) else {
                    return;
                };
                let Some(e) = self.editor_event(ui, e) else {
                    return;
                };
                let Some(e) = self.kr_event(ui, e) else {
                    return;
                };
                self.keys_event(ui, e);
            }
        }
    }
}

impl App for Secrets {
    fn start(&mut self, ui: &mut Ui, waker: Waker) {
        if let Some(focus) = self.preferences.take()
            && let Some(e) = self.component.open_preferences(ui, focus.as_deref())
        {
            self.problem(ui, e);
        }
        self.waker = Some(waker.clone());
        self.vault_start(ui, &waker);
        self.kr_start(ui);
        lock::watch(&waker);
        waker.send_after(IDLE_TICK, Local::Idle);
        self.unlock_detect_key(ui);
        if self.page == Page::Keys {
            self.keys_shown(ui);
        }
        if let Some(path) = self.initial.take() {
            self.choose_vault(ui, path);
        }
    }

    fn key(&mut self, _ui: &mut Ui, _k: &rot_ui::KeyPress) -> bool {
        self.activity = Instant::now();
        false
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) {
        let msg = match msg.downcast::<worker::Msg>() {
            Ok(m) => return self.vault_message(ui, *m),
            Err(m) => m,
        };
        let msg = match msg.downcast::<keyring::service::Msg>() {
            Ok(m) => return self.kr_message(ui, *m),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Local>() {
            Ok(l) => return self.local(ui, *l),
            Err(m) => m,
        };
        let msg = match msg.downcast::<Work>() {
            Ok(w) => return self.work(ui, *w),
            Err(m) => m,
        };
        let msg = match msg.downcast::<unlock::KeyFound>() {
            Ok(k) => return self.unlock_key_found(ui, *k),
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
        let old = std::mem::replace(&mut self.config, loaded.value);
        if old.view.sidebar != self.config.view.sidebar {
            let on = self.config.view.sidebar;
            self.vault_set_sidebar(ui, on);
        }
        if old.health.pwned != self.config.health.pwned {
            let on = self.config.health.pwned;
            self.health_set_breach(ui, on);
        }
        match problem_line(&loaded.problems) {
            Some(p) => self.problem(ui, p),
            None => self.say(ui, "Preferences reloaded."),
        }
        self.bind_keys(ui);
    }

    fn event(&mut self, ui: &mut Ui, e: Event) {
        self.on_event(ui, e);
    }
}

impl Secrets {
    fn local(&mut self, ui: &mut Ui, l: Local) {
        match l {
            Local::ClearClip(t) if t == self.clip_token => self.clear_clip(ui),
            Local::HideKeyring(t) => self.kr_hide(ui, t),
            Local::HideField(t) => self.detail_hide(ui, t),
            Local::TotpWarn(t) => self.detail_totp_warn(ui, t),
            Local::TotpDue(t) => self.detail_totp_due(ui, t),
            Local::Idle => self.idle_check(ui),
            Local::StatusExpired(t) if t == self.status_token => {
                ui.update(self.status, |s| s.clear_message());
            }
            Local::StatusExpired(_) => {}
            Local::ForceQuit => ui.quit(),
            Local::Session(e) => self.session_event(ui, e),
            Local::ClearClip(_) => {}
        }
    }
}
