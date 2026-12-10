use std::path::PathBuf;

use rot_ui::{
    Align, ButtonRole, ComboBox, Container, DialogBody, DialogButton, DialogResult, DialogSpec,
    DialogWidth, FILE_OK, FileDialog, Label, Layout, Space, Tone, Ui,
};
use rot_vault::interchange::Format;

use super::vault_page::Phase;
use super::worker::Req;
use super::{Pending, Secrets};
use crate::dialogs;

const FORMAT: &str = "format";
const FOLDER: &str = "folder";
const TOP_LEVEL: &str = "Top level";
const DETECT: &str = "Detect automatically";

const IMPORT_LABELS: [(&str, &str); 10] = [
    ("keepass-xml", "KeePass XML"),
    ("keepass-csv", "KeePass CSV"),
    ("bitwarden-json", "Bitwarden JSON"),
    ("bitwarden-csv", "Bitwarden CSV"),
    ("1pux", "1Password export (1PUX)"),
    ("1password-csv", "1Password CSV"),
    ("chrome-csv", "Chrome or Edge CSV"),
    ("firefox-csv", "Firefox CSV"),
    ("safari-csv", "Safari CSV"),
    ("pass", "pass password store"),
];

const EXPORT_LABELS: [(&str, &str, &str); 3] = [
    ("keepass-xml", "KeePass XML", "xml"),
    ("keepass-csv", "KeePass CSV", "csv"),
    ("bitwarden-json", "Bitwarden JSON", "json"),
];

fn caption(ui: &mut Ui, parent: rot_ui::Id<Container>, text: &str) {
    ui.add(
        parent,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
}

fn column(ui: &mut Ui, body: rot_ui::WidgetId) -> rot_ui::Id<Container> {
    ui.add(
        body,
        Container::new(),
        Layout::column().gap(Space::Sm).align(Align::Stretch),
    )
}

impl Secrets {
    pub(crate) fn import_pick(&mut self, ui: &mut Ui) {
        if self.vault.phase != Phase::Open {
            self.say(ui, "Unlock a vault first.");
            return;
        }
        let d = FileDialog::open()
            .title("Import from a file")
            .filter("Password exports", &["*.csv", "*.json", "*.xml", "*.1pux"])
            .filter("All files", &["*"]);
        let id = ui.open_file_dialog(d);
        self.tag(id, Pending::ImportPick);
    }

    pub(crate) fn import_folder(&mut self, ui: &mut Ui) {
        if !self.vault_ready(ui) {
            return;
        }
        let d = FileDialog::folder().title("Choose a pass password store");
        let id = ui.open_file_dialog(d);
        self.tag(id, Pending::ImportPick);
    }

    pub(crate) fn import_picked(&mut self, ui: &mut Ui, r: &DialogResult) {
        if !r.is(FILE_OK) {
            return;
        }
        let Some(path) = r.paths().into_iter().next() else {
            return;
        };
        let preset = if path.is_dir() {
            IMPORT_LABELS
                .iter()
                .position(|(n, _)| *n == "pass")
                .map_or(0, |i| i + 1)
        } else {
            0
        };
        let formats: Vec<String> = std::iter::once(DETECT.to_string())
            .chain(IMPORT_LABELS.iter().map(|(_, l)| (*l).to_string()))
            .collect();
        let folders: Vec<String> = std::iter::once(TOP_LEVEL.to_string())
            .chain(self.vault_folders().iter().map(|p| p.join(" / ")))
            .collect();
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let spec = DialogSpec::new(
            format!("Import {name}"),
            DialogBody::Custom(Box::new(move |ui, body| {
                let col = column(ui, body);
                caption(ui, col, "Format");
                let f = ui.add(col, ComboBox::new(formats, Some(preset)), Layout::default());
                ui.set_name(f, FORMAT);
                caption(ui, col, "Put the items in");
                let g = ui.add(col, ComboBox::new(folders, Some(0)), Layout::default());
                ui.set_name(g, FOLDER);
                ui.add(
                    col,
                    Label::new("Items already in the vault are skipped.")
                        .tone(Tone::Muted)
                        .wrap(true),
                    Layout::default(),
                );
            })),
        )
        .width(DialogWidth::Narrow)
        .button(DialogButton::new(
            dialogs::CANCEL,
            "Cancel",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(
            dialogs::OK,
            "Import",
            ButtonRole::Primary,
        ));
        self.open(ui, spec, Pending::ImportOptions(path));
    }

    pub(crate) fn import_run(&mut self, ui: &mut Ui, path: PathBuf, r: &mut DialogResult) {
        if !r.is(dialogs::OK) {
            return;
        }
        let format = r
            .index(FORMAT)
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| IMPORT_LABELS.get(i))
            .and_then(|(n, _)| Format::from_name(n));
        let into = r
            .index(FOLDER)
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.vault_folders().get(i).cloned())
            .unwrap_or_default();
        self.say(ui, "Importing\u{2026}");
        self.vault_send(ui, Req::Import { path, format, into });
    }

    pub(crate) fn export_options(&mut self, ui: &mut Ui) {
        if self.vault.phase != Phase::Open {
            self.say(ui, "Unlock a vault first.");
            return;
        }
        let formats: Vec<String> = EXPORT_LABELS
            .iter()
            .map(|(_, l, _)| (*l).to_string())
            .collect();
        let spec = DialogSpec::new(
            "Export the vault",
            DialogBody::Custom(Box::new(move |ui, body| {
                let col = column(ui, body);
                ui.add(
                    col,
                    Label::new(
                        "An export writes every password and secret as plain text. Anyone who can read the file can read them. Delete it as soon as you have used it.",
                    )
                    .tone(Tone::Warning)
                    .wrap(true),
                    Layout::default(),
                );
                caption(ui, col, "Format");
                let f = ui.add(col, ComboBox::new(formats, Some(0)), Layout::default());
                ui.set_name(f, FORMAT);
            })),
        )
        .width(DialogWidth::Narrow)
        .button(DialogButton::new(
            dialogs::CANCEL,
            "Cancel",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(
            dialogs::OK,
            "Choose a file\u{2026}",
            ButtonRole::Primary,
        ));
        self.open(ui, spec, Pending::ExportOptions);
    }

    pub(crate) fn export_picked(&mut self, ui: &mut Ui, r: &mut DialogResult) {
        if !r.is(dialogs::OK) {
            return;
        }
        let Some((name, label, ext)) = r.index(FORMAT).and_then(|i| EXPORT_LABELS.get(i)) else {
            return;
        };
        let Some(format) = Format::from_name(name) else {
            return;
        };
        let stem = self
            .vault
            .listing()
            .map_or_else(|| "Vault".to_string(), |l| l.info.name.clone());
        let d = FileDialog::save(format!("{stem}.{ext}")).title(format!("Export as {label}"));
        let id = ui.open_file_dialog(d);
        self.tag(id, Pending::ExportPick(format));
    }

    pub(crate) fn export_run(&mut self, ui: &mut Ui, format: Format, r: &DialogResult) {
        if !r.is(FILE_OK) {
            return;
        }
        if let Some(path) = r.paths().into_iter().next() {
            self.say(ui, "Exporting\u{2026}");
            self.vault_send(ui, Req::Export { path, format });
        }
    }
}
