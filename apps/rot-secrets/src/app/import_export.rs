use rot_ui::StatusReport;
use std::path::PathBuf;

use rot_sys::cancel::CancelToken;
use rot_ui::{
    Align, Button, ButtonRole, Checkbox, Column, ComboBox, Container, DialogBody, DialogButton,
    DialogLogic, DialogResult, DialogSpec, DialogWidth, Event, FILE_OK, FileDialog, Finish, Id,
    Label, Layout, LogicOut, Space, Table, Tone, Ui, Value, WidgetId, form_field,
};
use rot_vault::interchange::{self, Column as Field, Format, ImportReport, Mapping};

use super::keyring::model::{TextRows, set_rows};
use super::vault_page::Phase;
use super::worker::Req;
use super::{Pending, Secrets};
use crate::dialogs;

const FORMAT: &str = "format";
const FOLDER: &str = "folder";
const TOP_LEVEL: &str = "Top level";
const DETECT: &str = "Detect automatically";
const OTHER_CSV: &str = "Other CSV (choose the columns)";
const HEADER: &str = "header";
const COLUMN: &str = "column";
const NAME: &str = "name";
const PREVIEW_ROWS: usize = 6;
const MAX_FAILURES: usize = 8;
const TABLE_ROWS: usize = 6;
const COLUMN_CHARS: f32 = 16.0;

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

const ROLES: [&str; 11] = [
    "Skip",
    "Title",
    "Username",
    "Password",
    "Website",
    "Notes",
    "One-time password",
    "Folder",
    "Tags",
    "Favourite",
    "Custom field",
];

fn role_of(field: &Field) -> usize {
    match field {
        Field::Skip | Field::Fields => 0,
        Field::Title => 1,
        Field::Username => 2,
        Field::Password => 3,
        Field::Url => 4,
        Field::Notes => 5,
        Field::Totp => 6,
        Field::Folder => 7,
        Field::Tags => 8,
        Field::Favourite => 9,
        Field::Custom(_) => 10,
    }
}

fn field_of(role: usize, name: String) -> Field {
    match role {
        1 => Field::Title,
        2 => Field::Username,
        3 => Field::Password,
        4 => Field::Url,
        5 => Field::Notes,
        6 => Field::Totp,
        7 => Field::Folder,
        8 => Field::Tags,
        9 => Field::Favourite,
        10 => Field::Custom(name),
        _ => Field::Skip,
    }
}

fn caption(ui: &mut Ui, parent: Id<Container>, text: &str) {
    ui.add(
        parent,
        Label::new(text).tone(Tone::Muted),
        Layout::default(),
    );
}

fn column(ui: &mut Ui, body: WidgetId) -> Id<Container> {
    ui.add(
        body,
        Container::new(),
        Layout::column().gap(Space::Sm).align(Align::Stretch),
    )
}

fn guesses(first: &[String]) -> Vec<usize> {
    first
        .iter()
        .map(|cell| Field::named(cell).map_or(0, |f| role_of(&f)))
        .collect()
}

struct Controls {
    header: Id<Checkbox>,
    roles: Vec<Id<ComboBox>>,
    error: Id<Label>,
}

struct MappingDialog {
    rows: Vec<Vec<String>>,
    width: usize,
    controls: Option<Controls>,
}

impl MappingDialog {
    fn cell(&self, row: usize, column: usize) -> String {
        self.rows
            .get(row)
            .and_then(|r| r.get(column))
            .cloned()
            .unwrap_or_default()
    }

    fn guess(&self, ui: &mut Ui, c: &Controls) {
        let first = self.rows.first().cloned().unwrap_or_default();
        for (combo, role) in c.roles.iter().zip(guesses(&first)) {
            ui.update(*combo, |w| w.set_value(Some(role)));
        }
    }
}

impl DialogLogic for MappingDialog {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = column(ui, body);
        caption(
            ui,
            col,
            "Choose what each column holds. Columns set to Skip are left out.",
        );
        let columns: Vec<Column> = (0..self.width)
            .map(|i| Column::new(format!("Column {}", i + 1)).chars(COLUMN_CHARS))
            .collect();
        let table = ui.add(
            col,
            Table::new(columns, TextRows::default()).visible_rows(TABLE_ROWS),
            Layout::default(),
        );
        let rows = TextRows::keyed(self.rows.iter().enumerate().map(|(i, r)| {
            let cells = (0..self.width).map(|c| r.get(c).cloned().unwrap_or_default());
            (i.to_string(), cells.collect())
        }));
        set_rows(ui, table, rows);
        let first = self.rows.first().cloned().unwrap_or_default();
        let mut guessed = guesses(&first);
        let headed = guessed.iter().filter(|r| **r != 0).count() >= 2;
        if !headed {
            guessed.iter_mut().for_each(|r| *r = 0);
        }
        let header = ui.add(
            col,
            Checkbox::new("First row is a header", headed),
            Layout::default(),
        );
        ui.set_name(header, HEADER);
        let grid = dialogs::form(ui, col);
        let mut roles = Vec::new();
        for i in 0..self.width {
            let control = form_field(ui, grid, &format!("Column {}", i + 1));
            let combo = ui.add(
                control,
                ComboBox::new(ROLES, guessed.get(i).copied().or(Some(0))),
                Layout::default().grow(1.0),
            );
            ui.set_name(combo, format!("{COLUMN}{i}"));
            roles.push(combo);
        }
        let error = ui.add(
            col,
            Label::new("").tone(Tone::Urgent).wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        self.controls = Some(Controls {
            header,
            roles,
            error,
        });
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let Some(c) = &self.controls else {
            return LogicOut::Pass;
        };
        match e {
            Event::Toggled(w, on) if *w == c.header.id() => {
                if *on {
                    self.guess(ui, c);
                }
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        let Some(c) = &self.controls else {
            return Finish::Stay;
        };
        let header = ui.get(c.header).is_some_and(Checkbox::value);
        let picks: Vec<usize> = c
            .roles
            .iter()
            .map(|r| ui.get(*r).and_then(ComboBox::value).unwrap_or(0))
            .collect();
        if !picks.contains(&3) {
            ui.update(c.error, |l| {
                l.set_text("Choose the column that holds the password.")
            });
            ui.set_hidden(c.error, false);
            return Finish::Stay;
        }
        let mut values = vec![(HEADER.to_string(), Value::Bool(header))];
        for (i, role) in picks.iter().enumerate() {
            let name = if header {
                self.cell(0, i)
            } else {
                format!("Column {}", i + 1)
            };
            values.push((format!("{COLUMN}{i}"), Value::Index(Some(*role))));
            values.push((format!("{NAME}{i}"), Value::Text(name)));
        }
        Finish::Close(values)
    }
}

fn mapping_of(r: &DialogResult) -> Mapping {
    let mut columns = Vec::new();
    while let Some(role) = r.index(&format!("{COLUMN}{}", columns.len())) {
        let name = r
            .text(&format!("{NAME}{}", columns.len()))
            .unwrap_or_default()
            .trim()
            .to_string();
        let name = if name.is_empty() {
            format!("Column {}", columns.len() + 1)
        } else {
            name
        };
        columns.push(field_of(role, name));
    }
    Mapping {
        header: r.bool(HEADER).unwrap_or(false),
        columns,
    }
}

fn summary_spec(report: &ImportReport) -> DialogSpec {
    let lines = [
        rot_core::fmt::count(report.added, "item added", "items added"),
        rot_core::fmt::count(report.duplicates, "duplicate skipped", "duplicates skipped"),
        rot_core::fmt::count(report.attachments, "attachment kept", "attachments kept"),
        rot_core::fmt::count(report.failed.len(), "item failed", "items failed"),
    ];
    let failed: Vec<String> = report
        .failed
        .iter()
        .take(MAX_FAILURES)
        .cloned()
        .chain(
            (report.failed.len() > MAX_FAILURES)
                .then(|| format!("and {} more", report.failed.len() - MAX_FAILURES)),
        )
        .collect();
    DialogSpec::new(
        "Import finished",
        DialogBody::Custom(Box::new(move |ui, body| {
            let col = column(ui, body);
            for line in &lines {
                ui.add(col, Label::new(line.clone()), Layout::default());
            }
            for line in &failed {
                ui.add(
                    col,
                    Label::new(line.clone()).tone(Tone::Warning).wrap(true),
                    Layout::default(),
                );
            }
        })),
    )
    .width(DialogWidth::Narrow)
    .button(DialogButton::new(dialogs::OK, "Done", ButtonRole::Primary))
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
        if let Some(path) = r.paths().into_iter().next() {
            self.import_path(ui, path);
        }
    }

    pub(crate) fn import_path(&mut self, ui: &mut Ui, path: PathBuf) {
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
            .chain(std::iter::once(OTHER_CSV.to_string()))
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
        let into = r
            .index(FOLDER)
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.vault_folders().get(i).cloned())
            .unwrap_or_default();
        let chosen = r.index(FORMAT).and_then(|i| i.checked_sub(1));
        let generic = chosen == Some(IMPORT_LABELS.len());
        let named = chosen
            .and_then(|i| IMPORT_LABELS.get(i))
            .and_then(|(n, _)| Format::from_name(n));
        let format = if generic {
            None
        } else {
            named.or_else(|| interchange::detect(&path))
        };
        match format {
            Some(format) => self.import_start(ui, path, format, into),
            None if generic || is_csv(&path) => self.import_map(ui, path, into),
            None => self.problem(ui, "That file is not in a format Secrets can import."),
        }
    }

    fn import_map(&mut self, ui: &mut Ui, path: PathBuf, into: Vec<String>) {
        let rows = match interchange::preview(&path, PREVIEW_ROWS) {
            Ok(rows) => rows,
            Err(e) => {
                self.problem(ui, super::worker::explain(&e));
                return;
            }
        };
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            self.problem(ui, "That file has no rows to import.");
            return;
        }
        let spec = DialogSpec::with_logic(
            "Choose the columns",
            Box::new(MappingDialog {
                rows,
                width,
                controls: None,
            }),
        )
        .width(DialogWidth::Wide)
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
        self.open(ui, spec, Pending::ImportMapping { path, into });
    }

    pub(crate) fn import_mapped(
        &mut self,
        ui: &mut Ui,
        path: PathBuf,
        into: Vec<String>,
        r: &DialogResult,
    ) {
        if !r.is(dialogs::OK) {
            return;
        }
        let mapping = mapping_of(r);
        self.import_start(ui, path, Format::GenericCsv(mapping), into);
    }

    fn import_start(&mut self, ui: &mut Ui, path: PathBuf, format: Format, into: Vec<String>) {
        let cancel = CancelToken::new();
        self.vault
            .task
            .start(ui, "Importing\u{2026}", cancel.clone());
        self.vault_send(
            ui,
            Req::Import {
                path,
                format,
                into,
                cancel,
            },
        );
    }

    pub(crate) fn import_summary(&mut self, ui: &mut Ui, report: &ImportReport) {
        ui.open_dialog(summary_spec(report));
        self.say(
            ui,
            format!(
                "Imported {}.",
                rot_core::fmt::count(report.added, "item", "items")
            ),
        );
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
            "Export in plain text\u{2026}",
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

fn is_csv(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("csv"))
}
