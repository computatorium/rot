use std::cell::{Cell, RefCell};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rot_ui::{
    Align, Button, ButtonStyle, Container, DialogId, DialogResult, Event, FileDialog, Id, Label,
    Layout, Space, Ui, WidgetId,
};

const REMOVE_ICON: &str = "list-remove-symbolic;edit-delete-symbolic";
const ADD_LABEL: &str = "Add a program\u{2026}";
const PICKER_TITLE: &str = "Choose a program";
const PICKER_FILTER: &str = "Programs";
const PICKER_START: &str = "/usr/bin";
const EXECUTABLE_BITS: u32 = 0o111;

struct Row {
    row: Id<Container>,
    path: String,
    remove: Id<Button>,
}

pub enum Edit {
    Changed,
    Rejected(String),
}

pub struct ProgramsCtl {
    rows_box: Id<Container>,
    add: Id<Button>,
    rows: RefCell<Vec<Row>>,
    pending: Cell<Option<DialogId>>,
}

fn executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & EXECUTABLE_BITS != 0)
}

impl ProgramsCtl {
    pub fn add(ui: &mut Ui, parent: impl Into<WidgetId>, values: &[String]) -> ProgramsCtl {
        let column = ui.add(
            parent,
            Container::new(),
            Layout::column().gap(Space::Sm).grow(1.0),
        );
        let rows_box = ui.add(column, Container::new(), Layout::column().gap(Space::Sm));
        let add = ui.add(
            column,
            Button::new(ADD_LABEL),
            Layout::default().align_self(Align::Start),
        );
        let ctl = ProgramsCtl {
            rows_box,
            add,
            rows: RefCell::new(Vec::new()),
            pending: Cell::new(None),
        };
        ctl.fill(ui, values);
        ctl
    }

    fn push(&self, ui: &mut Ui, path: &str) {
        let row = ui.add(
            self.rows_box,
            Container::new(),
            Layout::row().gap(Space::Sm).align(Align::Center),
        );
        ui.add(row, Label::new(path), Layout::default().grow(1.0));
        let remove = ui.add(
            row,
            Button::icon(REMOVE_ICON)
                .tooltip("Remove")
                .style(ButtonStyle::Compact),
            Layout::default(),
        );
        self.rows.borrow_mut().push(Row {
            row,
            path: path.to_string(),
            remove,
        });
    }

    fn fill(&self, ui: &mut Ui, values: &[String]) {
        for r in self.rows.borrow_mut().drain(..) {
            ui.remove(r.row);
        }
        for v in values {
            self.push(ui, v);
        }
    }

    pub fn owns(&self, id: WidgetId) -> bool {
        id == self.add.id() || self.rows.borrow().iter().any(|r| r.remove.id() == id)
    }

    pub fn focusable(&self) -> Vec<WidgetId> {
        let mut out: Vec<WidgetId> = self.rows.borrow().iter().map(|r| r.remove.id()).collect();
        out.push(self.add.id());
        out
    }

    pub fn value(&self) -> Vec<String> {
        self.rows.borrow().iter().map(|r| r.path.clone()).collect()
    }

    pub fn set(&self, ui: &mut Ui, values: &[String]) {
        if self.value() != values {
            self.fill(ui, values);
        }
    }

    fn picked(&self, ui: &mut Ui, r: &DialogResult) -> Option<Edit> {
        let path = r.paths().first()?.clone();
        let text = path.to_string_lossy().to_string();
        if !executable(&path) {
            return Some(Edit::Rejected(format!("{text} is not a program")));
        }
        if self.value().contains(&text) {
            return Some(Edit::Rejected(format!("{text} is already listed")));
        }
        self.push(ui, &text);
        Some(Edit::Changed)
    }

    pub fn handle(&self, ui: &mut Ui, e: &Event) -> Option<Edit> {
        match e {
            Event::Clicked(id) if *id == self.add.id() => {
                let spec = FileDialog::open()
                    .title(PICKER_TITLE)
                    .start(PICKER_START)
                    .filter(PICKER_FILTER, &["*"]);
                self.pending.set(Some(ui.open_file_dialog(spec)));
                None
            }
            Event::Clicked(id) => {
                let at = self
                    .rows
                    .borrow()
                    .iter()
                    .position(|r| r.remove.id() == *id)?;
                let gone = self.rows.borrow_mut().remove(at);
                ui.remove(gone.row);
                Some(Edit::Changed)
            }
            Event::DialogClosed(id, r) if self.pending.get() == Some(*id) => {
                self.pending.set(None);
                self.picked(ui, r)
            }
            _ => None,
        }
    }
}
