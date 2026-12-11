use rot_ui::StatusReport;
use rot_ui::{
    Align, Button, ButtonStyle, DialogResult, FILE_OK, FileDialog, Id, Label, Layout, Space, Tone,
    Ui, WidgetId,
};
use rot_vault::Uuid;
use rot_vault::view::AttachmentView;

use super::worker::Req;
use super::{Pending, Secrets};

pub const ICON_OPEN: &str = "document-open-symbolic;document-open";
pub const ICON_SAVE: &str = "document-save-symbolic;document-save";

pub struct FileRow {
    name: String,
    open: Id<Button>,
    save: Id<Button>,
}

impl Secrets {
    pub(crate) fn attachments_show(&mut self, ui: &mut Ui, list: &[AttachmentView]) {
        if list.is_empty() {
            return;
        }
        let rows = self.detail_rows();
        super::keyform::caption(ui, rows, "Attachments");
        for a in list {
            let line = ui.add(
                rows,
                rot_ui::Container::new(),
                Layout::row().gap(Space::Sm).align(Align::Center),
            );
            ui.add(
                line,
                Label::new(format!(
                    "{} ({})",
                    a.name,
                    rot_core::fmt::bytes(a.size as u64)
                ))
                .tone(Tone::Normal),
                Layout::default().grow(1.0),
            );
            let open = ui.add(
                line,
                Button::icon(ICON_OPEN)
                    .style(ButtonStyle::Compact)
                    .tooltip("Open"),
                Layout::default(),
            );
            let save = ui.add(
                line,
                Button::icon(ICON_SAVE)
                    .style(ButtonStyle::Compact)
                    .tooltip("Save as\u{2026}"),
                Layout::default(),
            );
            self.detail_files_mut().push(FileRow {
                name: a.name.clone(),
                open,
                save,
            });
        }
    }

    pub(crate) fn attachments_click(&mut self, ui: &mut Ui, w: WidgetId) -> bool {
        let found = self
            .detail_files()
            .iter()
            .find(|f| f.open.id() == w || f.save.id() == w)
            .map(|f| (f.name.clone(), f.open.id() == w));
        let (Some((name, open)), Some(id)) = (found, self.detail_id()) else {
            return false;
        };
        if open {
            self.vault_send(ui, Req::OpenAttachment { id, name });
        } else {
            let stem = std::path::Path::new(&name)
                .file_name()
                .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
            let d = FileDialog::save(stem).title("Save the attachment");
            let dialog = ui.open_file_dialog(d);
            self.tag(dialog, Pending::AttachmentSave { id, name });
        }
        true
    }

    pub(crate) fn attachments_saved(
        &mut self,
        ui: &mut Ui,
        id: Uuid,
        name: String,
        r: &DialogResult,
    ) {
        if !r.is(FILE_OK) {
            return;
        }
        if let Some(to) = r.paths().into_iter().next() {
            self.vault_send(ui, Req::SaveAttachment { id, name, to });
        }
    }

    pub(crate) fn attachments_ready(&mut self, ui: &mut Ui, path: &std::path::Path) {
        if let Err(e) = rot_desktop::launch::open_path(path) {
            self.problem(ui, format!("Cannot open the attachment: {e}"));
        }
    }
}
