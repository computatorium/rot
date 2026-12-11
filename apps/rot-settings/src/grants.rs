use rot_core::shortcuts::{self, Grant, app_label};
use rot_ui::{
    Button, ButtonRole, Cell, Column, ColumnWidth, Container, DialogButton, DialogLogic,
    DialogSpec, DialogWidth, Event, Finish, Id, Label, Layout, LogicOut, Message, Space, Table,
    TableModel, Tone, Ui, Waker, WidgetId,
};

const CLOSE: u32 = 0;

struct Model {
    rows: Vec<Grant>,
}

impl TableModel for Model {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(g) = self.rows.get(row) else {
            return Cell::text("");
        };
        Cell::text(match column {
            0 => app_label(&g.app).to_string(),
            1 if g.description.is_empty() => g.id.clone(),
            1 => g.description.clone(),
            _ => g.keys.clone(),
        })
    }
}

struct Done {
    note: Option<String>,
    rows: Result<Vec<Grant>, String>,
}

struct Grants {
    waker: Option<Waker>,
    table: Option<Id<Table<Model>>>,
    revoke: Option<Id<Button>>,
    status: Option<Id<Label>>,
}

impl Grants {
    fn work(&self, app: Option<String>) {
        let Some(w) = &self.waker else { return };
        let spawned = w.spawn_job("app shortcuts", move || {
            let note =
                app.and_then(|app| match shortcuts::revoke(&app) {
                    Err(e) => Some(e.to_string()),
                    Ok(_) => rot_desktop::wm::request(
                        serde_json::json!({"request": "ungrab", "app": app}),
                    )
                    .err()
                    .map(|e| {
                        format!("Removed; the running session keeps them until the app closes: {e}")
                    }),
                });
            Done {
                note,
                rows: shortcuts::load().map_err(|e| e.to_string()),
            }
        });
        if let Err(e) = spawned {
            eprintln!("rot-settings: cannot start a worker thread: {e}");
        }
    }

    fn say(&self, ui: &mut Ui, text: Option<String>) {
        let Some(l) = self.status else { return };
        let text = text.unwrap_or_default();
        ui.set_hidden(l, text.is_empty());
        ui.update(l, |w| w.set_text(text));
    }
}

impl DialogLogic for Grants {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        ui.add(
            body,
            Label::new("Keys that apps asked for through the shortcuts portal and that you allowed. Revoking takes back all of an app's keys; it asks again next time.")
                .wrap(true),
            Layout::default(),
        );
        let columns = vec![
            Column::new("App").width(ColumnWidth::Fr(1.0)),
            Column::new("Does").width(ColumnWidth::Fr(2.0)),
            Column::new("Keys").width(ColumnWidth::Fr(1.0)),
        ];
        let table = ui.add(
            body,
            Table::new(columns, Model { rows: Vec::new() }).visible_rows(10),
            Layout::default().grow(1.0),
        );
        let row = ui.add(body, Container::new(), Layout::row().gap(Space::Sm));
        let revoke = ui.add(row, Button::new("Revoke app"), Layout::default());
        let status = ui.add(
            body,
            Label::new("").wrap(true).tone(Tone::Warning),
            Layout::default(),
        );
        ui.set_hidden(status, true);
        self.table = Some(table);
        self.revoke = Some(revoke);
        self.status = Some(status);
        self.work(None);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let Event::Clicked(id) = e else {
            return LogicOut::Pass;
        };
        if Some(*id) != self.revoke.map(|b| b.id()) {
            return LogicOut::Pass;
        }
        let app = self.table.and_then(|t| {
            let w = ui.get(t)?;
            let g = w.model().rows.get(w.cursor_row()?)?;
            Some(g.app.clone())
        });
        if app.is_some() {
            self.work(app);
        }
        LogicOut::Handled
    }

    fn finish(&mut self, _ui: &mut Ui, _button: u32) -> Finish {
        Finish::Close(Vec::new())
    }

    fn message(&mut self, ui: &mut Ui, msg: Message) -> Option<Message> {
        let done = *msg.downcast::<Done>().ok()?;
        let (rows, err) = match done.rows {
            Ok(r) => (r, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        if let Some(t) = self.table {
            ui.update(t, |w| w.update(|m| m.rows = rows));
        }
        self.say(ui, done.note.or(err));
        None
    }
}

pub fn dialog(waker: Option<Waker>) -> DialogSpec {
    let logic = Grants {
        waker,
        table: None,
        revoke: None,
        status: None,
    };
    DialogSpec::with_logic("Shortcuts given to apps", Box::new(logic))
        .width(DialogWidth::Wide)
        .modal(false)
        .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}
