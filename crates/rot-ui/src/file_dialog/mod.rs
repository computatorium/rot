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
    Breadcrumbs, Button, Cell, Column, ColumnWidth, ComboBox, Label, List, ListRow, SortDir,
    SplitPane, Table, TableModel, TextInput,
};

pub const FILE_CANCEL: u32 = 0;
pub const FILE_OK: u32 = 1;

const MAX_ENTRIES: usize = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Open { multiple: bool },
    Save,
    Folder,
}

mod dialog;
mod entries;
mod filter;
mod logic;
mod path;
mod path_field;
mod places;
mod verdict;

pub use filter::{Filter, glob_match};
use entries::*;
use logic::*;
use path::*;
use path_field::*;
use places::*;
use verdict::*;

#[derive(Clone, Debug)]
pub struct FileDialog {
    mode: Mode,
    title: Option<String>,
    start: Option<PathBuf>,
    suggested: String,
    filters: Vec<Filter>,
}

impl FileDialog {
    pub fn open() -> FileDialog {
        FileDialog::new(Mode::Open { multiple: false }, String::new())
    }

    pub fn save(suggested_name: impl Into<String>) -> FileDialog {
        FileDialog::new(Mode::Save, suggested_name.into())
    }

    pub fn folder() -> FileDialog {
        FileDialog::new(Mode::Folder, String::new())
    }
    fn new(mode: Mode, suggested: String) -> FileDialog {
        FileDialog {
            mode,
            title: None,
            start: None,
            suggested,
            filters: Vec::new(),
        }
    }

    pub fn multiple(mut self, yes: bool) -> FileDialog {
        if let Mode::Open { multiple } = &mut self.mode {
            *multiple = yes;
        }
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

    pub fn filter(mut self, name: impl Into<String>, patterns: &[&str]) -> FileDialog {
        self.filters.push(Filter::new(name, patterns));
        self
    }

    fn into_spec(self) -> DialogSpec {
        let (title, ok) = match self.mode {
            Mode::Open { multiple: false } => ("Open File", "Open"),
            Mode::Open { multiple: true } => ("Open Files", "Open"),
            Mode::Save => ("Save File", "Save"),
            Mode::Folder => ("Select Folder", "Select"),
        };
        let title = self.title.clone().unwrap_or_else(|| title.to_string());
        let logic = FileLogic::new(self, ok);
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
