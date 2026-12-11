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
mod state;
mod task;
mod totp_setup;
mod unlock;
mod vault_page;
mod vault_settings;

use crate::cmd::Command;
use std::path::PathBuf;

use rot_core::config::{LayerTexts, Loaded};
use rot_ui::StatusReport;
use rot_ui::standard::{Component, problem_line};
use rot_ui::{
    Align, App, ClipData, Container, DialogId, DialogResult, Event, Id, JobFailed, Layout,
    MESSAGE_CONFIRM, MenuItem, MenuSpec, Message, Space, StatusBar, Ui, Waker,
};
use rot_vault::Uuid;
use rot_vault::edit::VaultSettings;
use rot_vault::interchange::Format;

use self::detail::Detail;
use self::editor::Editor;
use self::groups::Groups;
use self::keyring::Keyring;
use self::keys::{KeysPage, Work};
use self::unlock::Unlock;
use self::vault_page::VaultPage;
use self::vault_settings::{SettingsState, Want};
use crate::clip;
use crate::config::Config;
use crate::gen_dialog;
use crate::worker;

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
    ForceQuit,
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
    clip: Option<ClipData>,
    clip_token: u64,
    pub(crate) tags: Vec<(DialogId, Pending)>,
    gen_fill: Option<Fill>,
    initial: Option<PathBuf>,
}

const ABOUT: rot_ui::About = rot_ui::about!("Secrets", "org.rot.Secrets");

fn menu_bar(sidebar: bool) -> rot_ui::MenuBar {
    rot_ui::standard_menu_bar(MenuSpec {
        zoom: false,
        fullscreen: false,
        file: vec![
            MenuItem::new("New item", Command::NewItem),
            MenuItem::new("New folder", Command::VaultNewGroup),
            MenuItem::separator(),
            MenuItem::new("Save changes", Command::Save),
            MenuItem::new("Revert changes", Command::Revert),
            MenuItem::separator(),
            MenuItem::new("Create a vault\u{2026}", Command::VaultCreate),
            MenuItem::new("Open a vault\u{2026}", Command::VaultOpen),
            MenuItem::separator(),
            MenuItem::new("Import\u{2026}", Command::VaultImport),
            MenuItem::new("Import a pass store\u{2026}", Command::VaultImportPass),
            MenuItem::new("Export\u{2026}", Command::VaultExport),
        ],
        edit: vec![
            MenuItem::new("Copy password", Command::CopySecret),
            MenuItem::new("Copy username", Command::CopyUsername),
            MenuItem::new("Copy one-time code", Command::VaultCopyTotp),
            MenuItem::new("Open website", Command::VaultOpenUrl),
            MenuItem::new("Show or hide password", Command::Reveal),
            MenuItem::separator(),
            MenuItem::new("Edit", Command::VaultEdit),
            MenuItem::new("Favourite", Command::VaultFavourite),
            MenuItem::new("History", Command::VaultHistory),
            MenuItem::new("Move to\u{2026}", Command::VaultMove),
            MenuItem::new("Rename folder", Command::VaultRenameGroup),
            MenuItem::new("Restore from trash", Command::VaultRestore),
            MenuItem::new("Delete", Command::Delete),
            MenuItem::separator(),
            MenuItem::new("Find", Command::Find),
        ],
        view: vec![
            MenuItem::new("Vault", Command::PageVault),
            MenuItem::new("Keyrings", Command::PageKeyring),
            MenuItem::new("Keys", Command::PageKeys),
            MenuItem::separator(),
            MenuItem::new("Sidebar", Command::VaultSidebar).checkable(sidebar),
            MenuItem::new("Refresh", Command::Refresh),
        ],
        menus: vec![
            (
                "Vault".into(),
                vec![
                    MenuItem::new("Lock", Command::LockAll),
                    MenuItem::new("Password generator", Command::Generate),
                    MenuItem::new("Type into previous window", Command::VaultAutotype),
                    MenuItem::separator(),
                    MenuItem::new("Vault settings\u{2026}", Command::VaultSettings),
                    MenuItem::new("Change master key\u{2026}", Command::VaultChangeKey),
                    MenuItem::new("Empty trash\u{2026}", Command::VaultEmptyTrash),
                ],
            ),
            (
                "Keyring".into(),
                vec![
                    MenuItem::new("New item", Command::KeyringNewItem),
                    MenuItem::new("New keyring", Command::KeyringNew),
                    MenuItem::separator(),
                    MenuItem::new("Lock or unlock", Command::KeyringLock),
                    MenuItem::new("Rename", Command::KeyringRename),
                    MenuItem::new("Make default", Command::KeyringDefault),
                    MenuItem::new("Delete keyring", Command::KeyringDelete),
                ],
            ),
            (
                "Keys".into(),
                vec![
                    MenuItem::new("Generate key", Command::KeyGenerate),
                    MenuItem::new("Import key", Command::KeyImport),
                    MenuItem::new("Copy public key", Command::KeyCopy),
                    MenuItem::new("Export public key", Command::KeyExport),
                    MenuItem::new("Add key to agent", Command::KeyAgent),
                    MenuItem::new("Remove key from agent", Command::KeyAgentRemove),
                    MenuItem::new("Delete key", Command::KeyDelete),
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
        worker: crate::worker::Worker,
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
        let vault = VaultPage::build(
            ui,
            vault_page,
            config.view.sidebar,
            config.health.pwned,
            worker,
        );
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
            clip: None,
            clip_token: 0,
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

    pub(crate) fn status_clear(&mut self, ui: &mut Ui) {
        ui.update(self.status, |s| s.clear_message());
    }

    fn bind_keys(&mut self, ui: &mut Ui) {
        let mut problems = self.component.unhandled::<Command>();
        problems.extend(self.component.bind(ui, &self.config.keys));
        if let Some(msg) = problem_line(&problems) {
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
        if self.component.handle_help(ui, self.menu, &ABOUT, c) {
            return;
        }
        if let Some(cmd) = Command::parse(c) {
            self.run(ui, cmd);
        }
    }

    fn run(&mut self, ui: &mut Ui, cmd: Command) {
        let vault = self.page == Page::Vault;
        match cmd {
            Command::Quit | Command::Close => self.quit(ui),
            Command::Preferences => {
                if let Some(e) = self.component.open_preferences(ui, None) {
                    self.problem(ui, e);
                }
            }
            Command::Find => self.find(ui),
            Command::Refresh => {
                self.vault_sync(ui);
                self.kr_refresh(ui);
                self.keys_reload(ui);
            }
            Command::PageVault => self.goto(ui, Page::Vault),
            Command::PageKeyring => self.goto(ui, Page::Keyring),
            Command::PageKeys => self.goto(ui, Page::Keys),
            Command::NewItem if vault => self.vault_new(ui),
            Command::NewItem | Command::KeyringNewItem => self.kr_new_item(ui),
            Command::KeyringNew => self.kr_new_keyring(ui),
            Command::KeyringLock => self.kr_lock_toggle(ui),
            Command::KeyringRename => self.kr_rename(ui),
            Command::KeyringDefault => self.kr_make_default(ui),
            Command::KeyringDelete => self.kr_delete_keyring(ui),
            Command::Delete if vault => self.vault_delete(ui),
            Command::Delete => self.kr_delete(ui),
            Command::Save if vault => self.editor_save(ui),
            Command::Save => self.kr_save(ui),
            Command::Revert if vault => self.editor_cancel(ui),
            Command::Revert => self.kr_revert(ui),
            Command::CopySecret if vault => self.detail_copy_password(ui),
            Command::CopySecret => self.kr_copy_secret(ui),
            Command::CopyUsername if vault => self.detail_copy_username(ui),
            Command::CopyUsername => self.kr_copy_username(ui),
            Command::Reveal if vault => self.detail_toggle_password(ui),
            Command::Reveal => self.kr_toggle_reveal(ui),
            Command::Generate => self.generator(ui, Fill::Copy),
            Command::LockAll => {
                self.vault_lock(ui, "Locked.", false);
                self.kr_lock_all(ui);
            }
            Command::VaultCreate => self.create_open(ui),
            Command::VaultOpen => self.unlock_pick_vault(ui),
            Command::VaultEdit => self.editor_edit(ui),
            Command::VaultRestore => self.vault_restore(ui),
            Command::VaultFavourite => self.detail_toggle_favourite(ui),
            Command::VaultCopyTotp => self.detail_copy_totp(ui),
            Command::VaultOpenUrl => self.detail_open_url(ui),
            Command::VaultSidebar => self.vault_toggle_sidebar(ui),
            Command::VaultImport => self.import_pick(ui),
            Command::VaultImportPass => self.import_folder(ui),
            Command::VaultNewGroup => self.groups_new(ui),
            Command::VaultRenameGroup => self.groups_rename(ui),
            Command::VaultMove => self.groups_move(ui),
            Command::VaultHistory => self.history_open(ui),
            Command::VaultAutotype => self.autotype_selected(ui),
            Command::VaultEmptyTrash => self.groups_empty_trash(ui),
            Command::VaultSettings => self.settings_request(ui, Want::Settings),
            Command::VaultChangeKey => self.settings_request(ui, Want::Key),
            Command::VaultExport => self.export_options(ui),
            Command::KeyAgent
            | Command::KeyAgentRemove
            | Command::KeyGenerate
            | Command::KeyImport
            | Command::KeyCopy
            | Command::KeyExport
            | Command::KeyDelete => self.keys_command(ui, cmd),
        }
    }

    fn quit(&mut self, ui: &mut Ui) {
        self.clear_clip(ui);
        if self.config.lock.on_quit {
            self.vault_lock(ui, "", false);
            if self.kr_lock_for_quit(ui) {
                return;
            }
        }
        self.close_window();
    }

    fn close_window(&self) {
        if let Some(w) = &self.waker {
            w.send(crate::resident::Call::CloseWindow);
        }
    }

    pub fn lock_now(&mut self, ui: &mut Ui, why: &str, forget: bool) {
        self.vault_lock(ui, why, forget);
    }

    pub fn show(&mut self, ui: &mut Ui, show: &crate::resident::Show) {
        if let Some(page) = &show.page {
            self.goto(ui, Page::from_name(page));
        }
        if let Some(path) = &show.vault {
            self.choose_vault(ui, path.clone());
        }
        if let Some(focus) = &show.preferences
            && let Some(e) = self.component.open_preferences(ui, focus.as_deref())
        {
            self.problem(ui, e);
        }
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
        self.waker = Some(waker);
        self.vault_send(ui, worker::Req::Resume);
        self.kr_start(ui);
        self.unlock_detect_key(ui);
        if self.page == Page::Keys {
            self.keys_shown(ui);
        }
        if let Some(path) = self.initial.take() {
            self.choose_vault(ui, path);
        }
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
            Local::ForceQuit => self.close_window(),
            Local::ClearClip(_) => {}
        }
    }
}

impl rot_ui::StatusReport for Secrets {
    fn status_bar(&self) -> rot_ui::Id<rot_ui::StatusBar> {
        self.status
    }
}
