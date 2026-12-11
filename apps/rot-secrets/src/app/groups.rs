use rot_ui::StatusReport;
use rot_ui::{
    ButtonRole, ClipData, ComboBox, DialogBody, DialogButton, DialogResult, DialogSpec,
    DialogWidth, DragActions, DragIcon, Layout, MESSAGE_CONFIRM, MessageDialog, Point, Ui,
};
use rot_vault::Uuid;
use rot_vault::edit::Edit;

use super::keyform::{caption, column};
use super::worker::Req;
use super::{Pending, Secrets};
use crate::dialogs;

pub const MIME: &str = "application/x-rot-secrets-rows";
pub const MOVE: DragActions = DragActions {
    copy: false,
    move_: true,
    ask: false,
};
const TARGET: &str = "target";
const TOP_LEVEL: &str = "Top level";
const LISTED: usize = 6;

#[derive(Default)]
pub struct Groups {
    drag: Option<(Vec<Uuid>, Vec<Vec<String>>)>,
}

fn joined(path: &[String]) -> String {
    path.join(" / ")
}

impl Secrets {
    fn groups_context(&self, ui: &Ui) -> Vec<String> {
        let (ids, groups) = self.vault_rows_selected(ui);
        if let [one] = groups.as_slice() {
            return one.clone();
        }
        ids.first()
            .and_then(|id| self.vault.summary_of(*id))
            .map(|e| e.group.clone())
            .unwrap_or_default()
    }

    pub(crate) fn groups_new(&mut self, ui: &mut Ui) {
        if !self.vault_ready(ui) {
            return;
        }
        let parent = self.groups_context(ui);
        let place = if parent.is_empty() {
            "at the top level".to_string()
        } else {
            format!("in {}", joined(&parent))
        };
        let spec = dialogs::prompt(
            "New folder",
            &format!("Create a folder {place}."),
            "",
            "Create",
        );
        self.open(ui, spec, Pending::NewGroup(parent));
    }

    pub(crate) fn groups_new_done(&mut self, ui: &mut Ui, parent: Vec<String>, r: &DialogResult) {
        if !r.is(dialogs::OK) {
            return;
        }
        let Some(name) = self.group_name(ui, r) else {
            return;
        };
        let mut path = parent;
        path.push(name);
        self.vault_send(ui, Req::apply(vec![Edit::CreateGroup(path)], None));
    }

    fn group_name(&mut self, ui: &mut Ui, r: &DialogResult) -> Option<String> {
        let name = r
            .text(dialogs::VALUE)
            .unwrap_or_default()
            .trim()
            .to_string();
        if name.is_empty() || name.contains('/') {
            self.problem(ui, "A folder name cannot be empty or contain a slash.");
            return None;
        }
        Some(name)
    }

    pub(crate) fn groups_rename(&mut self, ui: &mut Ui) {
        let (ids, groups) = self.vault_rows_selected(ui);
        let (true, [path]) = (ids.is_empty(), groups.as_slice()) else {
            self.say(ui, "Select one folder to rename.");
            return;
        };
        let name = path.last().cloned().unwrap_or_default();
        let spec = dialogs::prompt(
            "Rename folder",
            "Choose a new name for the folder.",
            &name,
            "Rename",
        );
        self.open(ui, spec, Pending::RenameGroup(path.clone()));
    }

    pub(crate) fn groups_rename_done(&mut self, ui: &mut Ui, from: Vec<String>, r: &DialogResult) {
        if !r.is(dialogs::OK) {
            return;
        }
        let Some(name) = self.group_name(ui, r) else {
            return;
        };
        let mut to = from.clone();
        to.pop();
        to.push(name);
        if to == from {
            return;
        }
        self.vault_send(ui, Req::apply(vec![Edit::RenameGroup { from, to }], None));
    }

    pub(crate) fn groups_delete(&mut self, ui: &mut Ui) {
        let (_, groups) = self.vault_rows_selected(ui);
        if groups.is_empty() {
            self.say(ui, "Select the items to delete.");
            return;
        }
        let mut dialog = MessageDialog::confirm(
            "Move folder to Trash",
            format!(
                "Move {} to the Trash with everything inside? You can restore it later.",
                rot_core::fmt::count(groups.len(), "folder", "folders")
            ),
            "Move to Trash",
        );
        for g in groups.iter().take(LISTED) {
            dialog = dialog.change(joined(g));
        }
        self.open(ui, dialog.spec(), Pending::DeleteGroups(groups));
    }

    pub(crate) fn groups_delete_done(&mut self, ui: &mut Ui, groups: Vec<Vec<String>>) {
        let edits = groups.into_iter().map(Edit::DeleteGroup).collect();
        self.vault.selected = None;
        self.detail_clear(ui);
        self.vault_send(ui, Req::apply(edits, None));
    }

    pub(crate) fn groups_empty_trash(&mut self, ui: &mut Ui) {
        if !self.vault_ready(ui) {
            return;
        }
        let spec = MessageDialog::confirm(
            "Empty the Trash",
            "Delete everything in the Trash for good? This cannot be undone.",
            "Empty Trash",
        )
        .destructive()
        .spec();
        self.open(ui, spec, Pending::EmptyTrash);
    }

    pub(crate) fn groups_empty_done(&mut self, ui: &mut Ui, r: &DialogResult) {
        if r.is(MESSAGE_CONFIRM) {
            self.vault.selected = None;
            self.detail_clear(ui);
            self.vault_send(ui, Req::apply(vec![Edit::EmptyTrash], None));
        }
    }

    pub(crate) fn groups_move(&mut self, ui: &mut Ui) {
        let (ids, groups) = self.vault_rows_selected(ui);
        if ids.is_empty() && groups.is_empty() {
            self.say(ui, "Select the items to move.");
            return;
        }
        let folders: Vec<Vec<String>> = self
            .vault_folders()
            .into_iter()
            .filter(|f| !groups.iter().any(|g| f.starts_with(g)))
            .collect();
        let labels: Vec<String> = std::iter::once(TOP_LEVEL.to_string())
            .chain(folders.iter().map(|f| joined(f)))
            .collect();
        let spec = DialogSpec::new(
            "Move to",
            DialogBody::Custom(Box::new(move |ui, body| {
                let col = column(ui, body);
                caption(ui, col, "Folder");
                let c = ui.add(col, ComboBox::new(labels, Some(0)), Layout::default());
                ui.set_name(c, TARGET);
                ui.set_focus(Some(c.id()));
            })),
        )
        .width(DialogWidth::Narrow)
        .button(DialogButton::new(
            dialogs::CANCEL,
            "Cancel",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(dialogs::OK, "Move", ButtonRole::Primary));
        self.open(
            ui,
            spec,
            Pending::MoveItems {
                ids,
                groups,
                folders,
            },
        );
    }

    pub(crate) fn groups_move_done(
        &mut self,
        ui: &mut Ui,
        ids: Vec<Uuid>,
        groups: Vec<Vec<String>>,
        folders: &[Vec<String>],
        r: &DialogResult,
    ) {
        if !r.is(dialogs::OK) {
            return;
        }
        let to = match r.index(TARGET) {
            Some(0) | None => Vec::new(),
            Some(i) => folders.get(i - 1).cloned().unwrap_or_default(),
        };
        self.groups_relocate(ui, ids, groups, to);
    }

    fn groups_relocate(
        &mut self,
        ui: &mut Ui,
        ids: Vec<Uuid>,
        groups: Vec<Vec<String>>,
        to: Vec<String>,
    ) {
        let mut edits = Vec::new();
        let moving: Vec<Uuid> = ids
            .into_iter()
            .filter(|id| self.vault.summary_of(*id).is_none_or(|e| e.group != to))
            .collect();
        if !moving.is_empty() {
            edits.push(Edit::Move {
                ids: moving,
                to: to.clone(),
            });
        }
        for from in groups {
            let Some(name) = from.last().cloned() else {
                continue;
            };
            if from.get(..from.len() - 1) == Some(to.as_slice()) {
                continue;
            }
            if to.starts_with(&from) {
                self.problem(ui, "A folder cannot be moved into itself.");
                return;
            }
            let mut dest = to.clone();
            dest.push(name);
            edits.push(Edit::RenameGroup { from, to: dest });
        }
        if edits.is_empty() {
            self.say(ui, "Those items are already there.");
            return;
        }
        self.vault_send(ui, Req::apply(edits, None));
    }

    pub(crate) fn groups_drag_started(&mut self, ui: &mut Ui) {
        if !self.vault_tree_mode() {
            return;
        }
        let (ids, groups) = self.vault_rows_selected(ui);
        let count = ids.len() + groups.len();
        if count == 0 {
            return;
        }
        let label = rot_core::fmt::count(count, "item", "items");
        self.groups.drag = Some((ids, groups));
        let data = ClipData::new().with_bytes(MIME, &b"rows"[..]);
        ui.start_drag(
            self.vault.tree(),
            data,
            MOVE,
            DragIcon { label, image: None },
        );
    }

    fn groups_target(&self, ui: &Ui, at: Point) -> Option<(u64, Vec<String>)> {
        let key = ui.get(self.vault.tree())?.key_at(at.x, at.y)?;
        match self.vault_row_at(ui, key)? {
            (None, path) => Some((key, path)),
            (Some(id), _) => {
                let group = self.vault.summary_of(id)?.group.clone();
                Some((key, group))
            }
        }
    }

    pub(crate) fn groups_drag_over(&mut self, ui: &mut Ui, at: Point) {
        let key = match self.groups_target(ui, at) {
            Some((key, _)) if self.vault_row_at(ui, key).is_some_and(|r| r.0.is_none()) => {
                Some(key)
            }
            _ => None,
        };
        ui.update(self.vault.tree(), |t| t.set_drop_key(key));
    }

    pub(crate) fn groups_drag_left(&mut self, ui: &mut Ui) {
        ui.update(self.vault.tree(), |t| t.set_drop_key(None));
    }

    pub(crate) fn groups_dropped(&mut self, ui: &mut Ui, at: Point) {
        self.groups_drag_left(ui);
        let to = self
            .groups_target(ui, at)
            .map(|(_, path)| path)
            .unwrap_or_default();
        if let Some((ids, groups)) = self.groups.drag.take() {
            self.groups_relocate(ui, ids, groups, to);
        }
    }
}
