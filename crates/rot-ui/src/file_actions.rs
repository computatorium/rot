use std::path::{Path, PathBuf};

use rot_core::fmt;
use rot_desktop::Entry as AppEntry;
use rot_desktop::mime::{Associations, MimeDb};
use rot_desktop::trash;

use crate::dialog::{
    ButtonRole, DialogBody, DialogButton, DialogId, DialogResult, DialogSpec, MESSAGE_CONFIRM,
    MessageDialog,
};
use crate::widget::Id;
use crate::widgets::{Menu, MenuBar, MenuItem};
use crate::{ClipData, Ui};

pub const OPEN_WITH: &str = "open_with";
rot_base::named! {
    pub enum FileAction {
        Reveal = "reveal",
        CopyPath = "copy_path",
        Rename = "rename",
        Trash = "trash",
    }
}

const CHOICE: &str = "openwith.";
const NAME: &str = "name";
const CANCEL: u32 = 0;
const OK: u32 = 1;
const FILE_MANAGER: &str = "rot-explorer";

pub fn valid_file_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("The name is empty.".into());
    }
    if name == "." || name == ".." {
        return Err(format!("\"{name}\" is not a usable name."));
    }
    if name.contains('/') || name.contains('\0') {
        return Err("A name cannot contain \"/\".".into());
    }
    if name.len() > 255 {
        return Err("The name is longer than 255 bytes.".into());
    }
    Ok(())
}

pub fn open_with_choice(command: &str) -> Option<usize> {
    command.strip_prefix(CHOICE)?.parse().ok()
}

#[derive(Default)]
pub struct OpenWith {
    apps: Vec<AppEntry>,
}

impl OpenWith {
    pub fn set(&mut self, db: &MimeDb, apps: &[AppEntry], mime: &str, exclude: &[&str]) {
        let assoc = Associations::load();
        self.apps = rot_desktop::mime::candidates(db, &assoc, apps, mime)
            .into_iter()
            .filter(|a| !exclude.contains(&a.id.as_str()))
            .cloned()
            .collect();
    }

    pub fn clear(&mut self) {
        self.apps.clear();
    }

    pub fn entries(&self) -> &[AppEntry] {
        &self.apps
    }

    pub fn menu(&self) -> Menu {
        let mut items: Vec<MenuItem> = self
            .apps
            .iter()
            .enumerate()
            .map(|(i, a)| MenuItem::new(a.name.replace('&', "&&"), format!("{CHOICE}{i}")))
            .collect();
        if items.is_empty() {
            items.push(MenuItem::new("No applications", "").disabled());
        }
        Menu::new(items)
    }

    pub fn sync(&self, bar: &mut MenuBar) -> bool {
        let menu = bar.set_submenu(OPEN_WITH, &self.menu());
        menu | bar.set_enabled(OPEN_WITH, !self.apps.is_empty())
    }

    pub fn launch(&self, command: &str, paths: &[PathBuf]) -> Option<anyhow::Result<()>> {
        let app = self.apps.get(open_with_choice(command)?)?;
        Some(rot_desktop::launch::launch_entry(app, paths))
    }
}

pub enum FileOutcome {
    Idle,
    Said(String),
    Problem(String),
    Renamed { from: PathBuf, to: PathBuf },
    Trashed(PathBuf),
}

enum Pending {
    Rename(PathBuf),
    Trash(PathBuf),
}

pub struct FileActions {
    open: OpenWith,
    exclude: &'static [&'static str],
    synced: Option<(Option<PathBuf>, bool)>,
}

impl FileActions {
    pub fn new(exclude: &'static [&'static str]) -> FileActions {
        FileActions {
            open: OpenWith::default(),
            exclude,
            synced: None,
        }
    }

    pub fn items() -> Vec<MenuItem> {
        items(Menu::new(Vec::new()))
    }

    pub fn set_target(
        &mut self,
        ui: &mut Ui,
        menu: Id<MenuBar>,
        db: &MimeDb,
        apps: Option<&[AppEntry]>,
        path: Option<&Path>,
    ) {
        let key = (path.map(Path::to_path_buf), apps.is_some());
        if self.synced.as_ref() == Some(&key) {
            return;
        }
        match (apps, path) {
            (Some(apps), Some(path)) => {
                let mime = db.type_of_path(path, false);
                self.open.set(db, apps, &mime, self.exclude);
            }
            _ => self.open.clear(),
        }
        self.synced = Some(key);
        let on = path.is_some();
        ui.update(menu, |m| {
            let mut changed = self.open.sync(m);
            for c in FileAction::ALL {
                changed |= m.set_enabled(c.name(), on);
            }
            changed
        });
    }

    pub fn context_items(&self) -> Vec<MenuItem> {
        items(self.open.menu())
    }

    pub fn command(
        &mut self,
        ui: &mut Ui,
        command: &str,
        path: Option<&Path>,
        confirm_trash: bool,
    ) -> Option<FileOutcome> {
        if open_with_choice(command).is_some() {
            let paths: Vec<PathBuf> = path.map(Path::to_path_buf).into_iter().collect();
            return Some(match self.open.launch(command, &paths)? {
                Ok(()) => FileOutcome::Idle,
                Err(e) => FileOutcome::Problem(format!("{e:#}")),
            });
        }
        let action = FileAction::parse(command)?;
        let Some(path) = path else {
            return Some(FileOutcome::Idle);
        };
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        Some(match action {
            FileAction::Reveal => {
                let argv = vec![FILE_MANAGER.to_string(), path.display().to_string()];
                match rot_desktop::launch::launch(&argv, None) {
                    Ok(()) => FileOutcome::Idle,
                    Err(e) => FileOutcome::Problem(format!("{e:#}")),
                }
            }
            FileAction::CopyPath => {
                ui.set_clipboard(ClipData::text(path.display().to_string()));
                FileOutcome::Said("Path copied.".into())
            }
            FileAction::Rename => {
                let stem = path.file_stem().map_or(name.chars().count(), |s| {
                    s.to_string_lossy().chars().count()
                });
                let spec =
                    DialogSpec::new("Rename", DialogBody::Text(format!("New name for {name}.")))
                        .text_field_selected(NAME, "Name", name, 0..stem)
                        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
                        .button(DialogButton::new(OK, "Rename", ButtonRole::Primary));
                ui.open_dialog_tagged(spec, Pending::Rename(path.to_path_buf()));
                FileOutcome::Idle
            }
            FileAction::Trash if confirm_trash => {
                let m = MessageDialog::confirm(
                    "Move to trash",
                    format!("Move {name} to the trash?"),
                    "Move to trash",
                );
                ui.open_dialog_tagged(m.spec(), Pending::Trash(path.to_path_buf()));
                FileOutcome::Idle
            }
            FileAction::Trash => trash_path(path),
        })
    }

    pub fn dialog_closed(
        &mut self,
        ui: &mut Ui,
        id: DialogId,
        result: &DialogResult,
    ) -> Option<FileOutcome> {
        let pending = ui.take_dialog_tag::<Pending>(id)?;
        Some(match pending {
            Pending::Rename(from) if result.is(OK) => {
                rename(&from, result.text(NAME).unwrap_or_default())
            }
            Pending::Trash(path) if result.is(MESSAGE_CONFIRM) => trash_path(&path),
            _ => FileOutcome::Idle,
        })
    }
}

fn items(open_with: Menu) -> Vec<MenuItem> {
    vec![
        MenuItem::submenu_id("Open &with", OPEN_WITH, open_with),
        MenuItem::new("Show in &folder", FileAction::Reveal),
        MenuItem::new("Copy &path", FileAction::CopyPath),
        MenuItem::separator(),
        MenuItem::new("&Rename\u{2026}", FileAction::Rename),
        MenuItem::new("Move to &trash", FileAction::Trash),
    ]
}

fn rename(from: &Path, name: &str) -> FileOutcome {
    let name = name.trim();
    if let Err(why) = valid_file_name(name) {
        return FileOutcome::Problem(format!("Not renamed: {why}"));
    }
    let Some(dir) = from.parent() else {
        return FileOutcome::Idle;
    };
    let to = dir.join(name);
    if to == from {
        return FileOutcome::Idle;
    }
    match rot_sys::fsutil::rename_noreplace(from, &to) {
        Ok(()) => FileOutcome::Renamed {
            from: from.to_path_buf(),
            to,
        },
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            FileOutcome::Problem(format!("Not renamed: {name} already exists."))
        }
        Err(e) => FileOutcome::Problem(format!("Not renamed: {e}.")),
    }
}

fn trash_path(path: &Path) -> FileOutcome {
    let data_home = rot_sys::fsutil::xdg_data_home().unwrap_or_else(|_| {
        rot_sys::fsutil::home()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(".local/share")
    });
    let home = trash::home_trash(&data_home);
    let now = fmt::iso_local(fmt::now());
    match trash::trash_path(path, &home, rot_sys::user::uid(), &now) {
        Ok(_) => FileOutcome::Trashed(path.to_path_buf()),
        Err(e) => FileOutcome::Problem(format!("Cannot move to the trash: {e}.")),
    }
}
