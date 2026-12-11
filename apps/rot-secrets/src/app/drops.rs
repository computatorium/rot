use rot_ui::StatusReport;
use std::path::PathBuf;

use rot_ui::{ClipData, Ui, WidgetId};

use super::Secrets;
use super::vault_page::Phase;
use crate::worker::Req;

pub const URI_LIST: &str = "text/uri-list";
const VAULT_EXT: &str = "kdbx";

impl Secrets {
    pub(crate) fn drops_accept(&self, ui: &mut Ui) {
        let root = ui.root();
        ui.accept_drops(root, &[URI_LIST]);
        ui.accept_drops(self.vault.detail_parent(), &[URI_LIST]);
    }

    pub(crate) fn files_dropped(&mut self, ui: &mut Ui, target: WidgetId, data: &ClipData) {
        let bytes = data.produce(URI_LIST).unwrap_or_default();
        let paths: Vec<PathBuf> = rot_ui::uri_list_paths(&bytes)
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
        if paths.is_empty() {
            return;
        }
        if target == self.vault.detail_parent().id() && self.vault.phase == Phase::Open {
            self.attach_dropped(ui, paths);
            return;
        }
        let is_vault = |p: &PathBuf| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(VAULT_EXT))
        };
        if let Some(vault) = paths.iter().find(|p| is_vault(p)) {
            self.choose_vault(ui, vault.clone());
        } else if self.vault_ready(ui)
            && let Some(first) = paths.into_iter().next()
        {
            self.import_path(ui, first);
        }
    }

    fn attach_dropped(&mut self, ui: &mut Ui, paths: Vec<PathBuf>) {
        if self.editor_active() {
            self.editor_add_files(ui, paths);
            return;
        }
        let Some(id) = self.detail_id() else {
            self.say(ui, "Select an item to attach the files to.");
            return;
        };
        self.say(ui, "Attaching\u{2026}");
        self.vault_send(
            ui,
            Req::Apply {
                edits: Vec::new(),
                select: Some(id),
                attach: paths,
            },
        );
    }
}
