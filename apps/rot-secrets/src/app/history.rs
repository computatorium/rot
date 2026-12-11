use rot_sys::secret::Secret;
use rot_ui::StatusReport;
use rot_ui::{
    Button, ButtonRole, Column, ColumnWidth, DialogButton, DialogLogic, DialogResult, DialogSpec,
    DialogWidth, Event, Finish, Id, Label, Layout, LogicOut, MessageDialog, Table, Tone, Ui, Value,
    WidgetId,
};
use rot_vault::Uuid;
use rot_vault::edit::{Edit, EntryDraft};
use rot_vault::view::{
    ATTACHMENTS, EXPIRY, HistoryView, NOTES, OTP, PASSWORD, TAGS, TITLE, URL, USERNAME,
};

use super::keyform::column;
use super::keyring::model::{TextRows, key_of};
use super::{Pending, Secrets};
use crate::dialogs;
use crate::worker::Req;

pub const SHOW: u32 = 2;
pub const RESTORE: u32 = 3;
pub const DELETE: u32 = 4;
pub const COPY: u32 = 5;
const INDEX: &str = "index";
const MASK: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

fn field_label(name: &str) -> &str {
    match name {
        TITLE => "Title",
        USERNAME => "Username",
        PASSWORD => "Password",
        URL => "Website",
        NOTES => "Notes",
        OTP => "One-time password",
        TAGS => "Tags",
        ATTACHMENTS => "Attachments",
        EXPIRY => "Expiry",
        other => other,
    }
}

fn row_key(index: usize) -> u64 {
    key_of(&format!("v{index}"))
}

struct Versions {
    rows: Vec<HistoryView>,
    table: Option<Id<Table<TextRows>>>,
    error: Option<Id<Label>>,
}

impl DialogLogic for Versions {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let col = column(ui, body);
        let last = self.rows.len().saturating_sub(1);
        let rows = TextRows::keyed(self.rows.iter().enumerate().map(|(i, h)| {
            let changed = if h.changed.is_empty() {
                if i == last {
                    "First version".to_string()
                } else {
                    "No visible change".to_string()
                }
            } else {
                h.changed
                    .iter()
                    .map(|n| field_label(n))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            (
                format!("v{}", h.index),
                vec![rot_core::fmt::datetime(h.modified), changed],
            )
        }));
        let table = ui.add(
            col,
            Table::new(
                vec![
                    Column::new("Saved").chars(20.0),
                    Column::new("Changed").width(ColumnWidth::Fr(1.0)),
                ],
                rows,
            )
            .visible_rows(8),
            Layout::default().grow(1.0),
        );
        let error = ui.add(
            col,
            Label::new("Choose a version first.")
                .tone(Tone::Warning)
                .wrap(true),
            Layout::default(),
        );
        ui.set_hidden(error, true);
        if !self.rows.is_empty() {
            ui.update(table, |t| t.select_row(0));
        }
        ui.set_focus(Some(table.id()));
        self.table = Some(table);
        self.error = Some(error);
    }

    fn event(&mut self, _ui: &mut Ui, _e: &Event) -> LogicOut {
        LogicOut::Pass
    }

    fn finish(&mut self, ui: &mut Ui, _button: u32) -> Finish {
        let chosen = self
            .table
            .and_then(|t| ui.get(t))
            .and_then(Table::cursor_key)
            .and_then(|k| self.rows.iter().find(|h| row_key(h.index) == k))
            .map(|h| h.index);
        match chosen {
            Some(i) => Finish::Close(vec![(INDEX.to_string(), Value::Index(Some(i)))]),
            None => {
                if let Some(e) = self.error {
                    ui.set_hidden(e, false);
                }
                Finish::Stay
            }
        }
    }
}

pub struct Shown {
    pub password: Secret,
}

impl Secrets {
    pub(crate) fn history_open(&mut self, ui: &mut Ui) {
        let Some(d) = self.detail_current() else {
            self.say(ui, "Select an item first.");
            return;
        };
        if d.history.is_empty() {
            self.say(ui, "This item has no earlier versions.");
            return;
        }
        let id = d.summary.id;
        let title = format!("History of {}", d.summary.title);
        let logic = Versions {
            rows: d.history.clone(),
            table: None,
            error: None,
        };
        let spec = DialogSpec::with_logic(title, Box::new(logic))
            .width(DialogWidth::Normal)
            .button(DialogButton::new(
                dialogs::CANCEL,
                "Close",
                ButtonRole::Cancel,
            ))
            .button(
                DialogButton::new(DELETE, "Delete version", ButtonRole::Secondary).destructive(),
            )
            .button(DialogButton::new(SHOW, "Show", ButtonRole::Secondary))
            .button(DialogButton::new(RESTORE, "Restore", ButtonRole::Primary));
        self.open(ui, spec, Pending::History(id));
    }

    pub(crate) fn history_done(&mut self, ui: &mut Ui, id: Uuid, r: &DialogResult) {
        let Some(index) = r.index(INDEX) else { return };
        if r.is(SHOW) {
            self.vault_send(ui, Req::Revision { id, index });
        } else if r.is(RESTORE) {
            self.vault_send(
                ui,
                Req::apply(vec![Edit::RestoreHistory { id, index }], Some(id)),
            );
        } else if r.is(DELETE) {
            let spec = MessageDialog::confirm(
                "Delete version",
                "Delete this earlier version for good? This cannot be undone.",
                "Delete",
            )
            .destructive()
            .spec();
            self.open(ui, spec, Pending::DeleteVersion(id, index));
        }
    }

    pub(crate) fn history_delete(&mut self, ui: &mut Ui, id: Uuid, index: usize) {
        self.vault_send(
            ui,
            Req::apply(vec![Edit::DeleteHistory { id, index }], Some(id)),
        );
    }

    pub(crate) fn history_show(&mut self, ui: &mut Ui, d: EntryDraft) {
        let mut lines: Vec<(String, String)> = vec![
            ("Title".to_string(), d.title.clone()),
            ("Username".to_string(), d.username.clone()),
            (
                "Password".to_string(),
                if d.password.is_empty() {
                    String::new()
                } else {
                    MASK.to_string()
                },
            ),
            ("Website".to_string(), d.url.clone()),
            ("Notes".to_string(), d.notes.clone()),
        ];
        if !d.tags.is_empty() {
            lines.push(("Tags".to_string(), d.tags.join(", ")));
        }
        if let Some(t) = d.expires {
            lines.push(("Expires".to_string(), rot_core::fmt::datetime(t)));
        }
        for (name, value) in &d.custom {
            let text = if value.is_protected() {
                MASK.to_string()
            } else {
                value.as_str().to_string()
            };
            lines.push((name.clone(), text));
        }
        lines.retain(|(_, v)| !v.is_empty());
        let spec = DialogSpec::new(
            "Earlier version",
            rot_ui::DialogBody::Custom(Box::new(move |ui, body| {
                let col = column(ui, body);
                for (name, value) in lines {
                    super::keyform::caption(ui, col, &name);
                    ui.add(col, Label::new(value).wrap(true), Layout::default());
                }
            })),
        )
        .width(DialogWidth::Normal)
        .button(DialogButton::new(
            dialogs::CANCEL,
            "Close",
            ButtonRole::Cancel,
        ))
        .button(DialogButton::new(
            COPY,
            "Copy password",
            ButtonRole::Primary,
        ));
        self.open(
            ui,
            spec,
            Pending::Revision(Box::new(Shown {
                password: d.password,
            })),
        );
    }

    pub(crate) fn history_shown_done(&mut self, ui: &mut Ui, shown: &Shown, r: &DialogResult) {
        if r.is(COPY) {
            if shown.password.is_empty() {
                self.say(ui, "That version had no password.");
            } else {
                self.copy_secret_text(ui, shown.password.expose(), "the old password");
            }
        }
    }
}
