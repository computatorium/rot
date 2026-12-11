use crate::widget::{Constraint, MeasureCx, Measured};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use crate::dialog::{
    ButtonRole, DialogButton, DialogId, DialogLogic, DialogSpec, DialogWidth, Finish, LogicOut,
    PATHS_KEY, Value,
};
use crate::layout::{Direction, Layout, Space};
use crate::theme::Tone;
use crate::ui::Ui;
use crate::widget::{
    Access, Container, CursorShape, Cx, Event, Id, ImeState, Input, Key, KeyPress, PaintCx, Widget,
    WidgetId,
};
use crate::widgets::{
    Breadcrumbs, Button, Cell, Checkbox, Column, ColumnWidth, ComboBox, Label, List, ListRow,
    SortDir, SplitPane, Table, TableModel, TextInput,
};

pub const FILE_CANCEL: u32 = 0;
pub const FILE_OK: u32 = 1;
pub const FILTER_KEY: &str = "filter";

pub fn choice_key(id: &str) -> String {
    format!("choice:{id}")
}

const MAX_ENTRIES: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Open { multiple: bool },
    Save,
    Folder { multiple: bool },
    SaveInto,
}

impl Mode {
    fn multiple(self) -> bool {
        matches!(
            self,
            Mode::Open { multiple: true } | Mode::Folder { multiple: true }
        )
    }

    fn folders(self) -> bool {
        matches!(self, Mode::Folder { .. } | Mode::SaveInto)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub initial: String,
}

mod dialog;
mod entries;
mod filter;
mod logic;
mod path;
mod path_field;
mod places;
mod verdict;

use entries::*;
pub use filter::{Filter, glob_match};
use logic::*;
use path::*;
use path_field::*;
use places::*;
pub use places::{Place, user_places};
use verdict::*;

#[derive(Clone, Debug)]
pub struct FileDialog {
    mode: Mode,
    title: Option<String>,
    accept: Option<String>,
    start: Option<PathBuf>,
    suggested: String,
    names: Vec<String>,
    filters: Vec<Filter>,
    current_filter: usize,
    choices: Vec<Choice>,
    hidden: bool,
}

impl FileDialog {
    pub fn open() -> FileDialog {
        FileDialog::new(Mode::Open { multiple: false }, String::new())
    }

    pub fn save(suggested_name: impl Into<String>) -> FileDialog {
        FileDialog::new(Mode::Save, suggested_name.into())
    }

    pub fn folder() -> FileDialog {
        FileDialog::new(Mode::Folder { multiple: false }, String::new())
    }

    pub fn save_into(names: Vec<String>) -> FileDialog {
        let mut d = FileDialog::new(Mode::SaveInto, String::new());
        d.names = names;
        d
    }

    fn new(mode: Mode, suggested: String) -> FileDialog {
        FileDialog {
            mode,
            title: None,
            accept: None,
            start: None,
            suggested,
            names: Vec::new(),
            filters: Vec::new(),
            current_filter: 0,
            choices: Vec::new(),
            hidden: false,
        }
    }

    pub fn multiple(mut self, yes: bool) -> FileDialog {
        if let Mode::Open { multiple } | Mode::Folder { multiple } = &mut self.mode {
            *multiple = yes;
        }
        self
    }

    pub fn accept_label(mut self, label: impl Into<String>) -> FileDialog {
        self.accept = Some(label.into());
        self
    }

    pub fn add_filter(mut self, f: Filter) -> FileDialog {
        self.filters.push(f);
        self
    }

    pub fn current_filter(mut self, index: usize) -> FileDialog {
        self.current_filter = index;
        self
    }

    pub fn show_hidden(mut self, on: bool) -> FileDialog {
        self.hidden = on;
        self
    }

    pub fn choice(mut self, c: Choice) -> FileDialog {
        self.choices.push(c);
        self
    }
    pub fn title(mut self, t: impl Into<String>) -> FileDialog {
        self.title = Some(t.into());
        self
    }

    pub fn start(mut self, dir: impl Into<PathBuf>) -> FileDialog {
        self.start = Some(dir.into());
        self
    }

    pub fn filter(self, name: impl Into<String>, patterns: &[&str]) -> FileDialog {
        self.add_filter(Filter::new(name, patterns))
    }

    pub fn into_spec(self) -> DialogSpec {
        let (title, ok) = match self.mode {
            Mode::Open { multiple: false } => ("Open file", "Open"),
            Mode::Open { multiple: true } => ("Open files", "Open"),
            Mode::Save => ("Save file", "Save"),
            Mode::Folder { multiple: false } => ("Select folder", "Select"),
            Mode::Folder { multiple: true } => ("Select folders", "Select"),
            Mode::SaveInto => ("Save files", "Save"),
        };
        let title = self.title.clone().unwrap_or_else(|| title.to_string());
        let ok = self.accept.clone().unwrap_or_else(|| ok.to_string());
        let logic = FileLogic::new(self, ok.clone());
        DialogSpec::with_logic(title, Box::new(logic))
            .width(DialogWidth::Wide)
            .button(DialogButton::new(FILE_CANCEL, "Cancel", ButtonRole::Cancel))
            .button(DialogButton::new(FILE_OK, ok, ButtonRole::Primary))
    }
}

impl Ui {
    pub fn open_file_dialog(&mut self, spec: FileDialog) -> DialogId {
        self.open_dialog(spec.into_spec())
    }
}
