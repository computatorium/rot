use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rot_core::fmt;
use rot_ui::{
    Align, Cell, Column, ColumnWidth, Container, DragAction, DragActions, Empty, IconGrid, Id,
    Layout, SortDir, Table, TableModel, Thumbs, Tone, Ui, WidgetId,
};

use crate::app::Loc;
use crate::config::{COLUMN_TITLES, Config, View};
use crate::model::{Group, Item, Rows, SortSpec};
use crate::props;
use crate::watch::Watcher;

pub const URI_LIST: &str = "text/uri-list";

pub fn thumbable(mime: &str) -> bool {
    mime.starts_with("image/")
        || mime.starts_with("video/")
        || mime.starts_with("audio/")
        || mime.starts_with("font/")
        || mime == "application/pdf"
        || mime == "application/epub+zip"
        || mime.starts_with("application/vnd.oasis.opendocument")
        || mime.starts_with("application/vnd.openxmlformats-officedocument")
}

#[derive(Clone)]
pub struct DirModel {
    pub rows: Rc<RefCell<Rows>>,
    pub thumbs: Rc<Thumbs>,
    pub thumbs_on: Rc<std::cell::Cell<bool>>,
}

impl TableModel for DirModel {
    fn len(&self) -> usize {
        self.rows.borrow().len()
    }
    fn key(&self, row: usize) -> u64 {
        self.rows.borrow().get(row).map_or(0, Item::key)
    }
    fn row_of_key(&self, key: u64) -> Option<usize> {
        self.rows.borrow().row_of(key)
    }
    fn icon(&self, row: usize) -> Option<std::borrow::Cow<'_, str>> {
        let rows = self.rows.borrow();
        rows.get(row)
            .and_then(|it| rows.icon(it))
            .map(|chain| std::borrow::Cow::Owned(chain.to_string()))
    }
    fn thumbnail(&self, row: usize) -> Option<rot_ui::Image> {
        let rows = self.rows.borrow();
        let it = rows.get(row)?;
        if !self.thumbs_on.get() || it.is_dir || it.trashed.is_some() || !thumbable(&it.mime) {
            return None;
        }
        self.thumbs.get(it.key(), it.mtime, &it.path)
    }
    fn group(&self, row: usize) -> Option<std::borrow::Cow<'_, str>> {
        let rows = self.rows.borrow();
        rows.get(row)
            .and_then(|it| rows.group_label(it))
            .map(std::borrow::Cow::Owned)
    }
    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let rows = self.rows.borrow();
        let Some(it) = rows.get(row) else {
            return Cell::text("");
        };
        let c = match column {
            0 => Cell::text(it.name.clone())
                .bold(it.is_dir)
                .marks(rows.marks(it)),
            1 => {
                if it.is_dir {
                    Cell::text("")
                } else {
                    Cell::number(fmt::bytes(it.size))
                }
            }
            2 => match &it.trashed {
                Some(t) => Cell::text(
                    t.deleted
                        .replace('T', " ")
                        .chars()
                        .take(16)
                        .collect::<String>(),
                ),
                None => Cell::text(fmt::datetime(it.mtime)),
            },
            3 => match &it.trashed {
                Some(t) => Cell::text(
                    t.original
                        .parent()
                        .map_or_else(String::new, |p| p.display().to_string()),
                ),
                None => Cell::text(it.type_text()),
            },
            4 => Cell::text(props::mode_string(it.mode)),
            _ => Cell::text(props::user_name(it.uid)),
        };
        if it.broken {
            c.tone(Tone::Urgent)
        } else if it.hidden() {
            c.muted()
        } else {
            c
        }
    }
}

pub type DirTable = Table<DirModel>;
pub type DirGrid = IconGrid<DirModel>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableMode {
    Details,
    Compact,
    Trash,
}

impl TableMode {
    pub fn of(view: View, trash: bool) -> TableMode {
        match (trash, view) {
            (true, _) => TableMode::Trash,
            (false, View::Compact) => TableMode::Compact,
            (false, _) => TableMode::Details,
        }
    }
}

const NAME_MIN_CHARS: f32 = 20.0;

fn columns(mode: TableMode, shown: &[u8]) -> Vec<Column> {
    let name = || {
        Column::new("Name")
            .width(ColumnWidth::Fr(1.0))
            .min_chars(NAME_MIN_CHARS)
            .sortable(true)
            .editable(mode != TableMode::Trash, true)
    };
    match mode {
        TableMode::Compact => vec![name()],
        TableMode::Trash => vec![
            name(),
            Column::new("Size").chars(11.0).numeric(true).sortable(true),
            Column::new("Deleted").chars(18.0).sortable(true),
            Column::new("Original location").chars(35.0).sortable(true),
        ],
        TableMode::Details => COLUMN_TITLES
            .iter()
            .enumerate()
            .map(|(i, title)| {
                let on = u8::try_from(i).is_ok_and(|i| shown.contains(&i));
                let c = match i {
                    0 => name(),
                    1 => Column::new(*title).chars(11.0).numeric(true),
                    2 => Column::new(*title).chars(18.0),
                    3 => Column::new(*title).chars(26.0),
                    _ => Column::new(*title).chars(12.0),
                };
                c.sortable(true).visible(on)
            })
            .collect(),
    }
}

pub fn full_order(shown: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = shown.iter().map(|c| usize::from(*c)).collect();
    let rest: Vec<usize> = (0..COLUMN_TITLES.len())
        .filter(|c| !order.contains(c))
        .collect();
    order.extend(rest);
    order
}

pub fn sort_dir(sort: SortSpec) -> SortDir {
    if sort.desc {
        SortDir::Desc
    } else {
        SortDir::Asc
    }
}

pub struct Pane {
    pub holder: Id<Container>,
    pub table: Id<DirTable>,
    pub grid: Id<DirGrid>,
    pub view: View,
    pub mode: TableMode,
    pub shown: Vec<u8>,
    pub rows: Rc<RefCell<Rows>>,
    pub loc: Loc,
    pub history: Vec<Loc>,
    pub hpos: usize,
    pub sort: SortSpec,
    pub show_hidden: bool,
    pub rev: u64,
    pub stop: Arc<AtomicBool>,
    pub watcher: Option<Watcher>,
    pub loaded: bool,
    pub pending: Vec<(Vec<PathBuf>, Vec<Item>)>,
    pub restore_keys: Vec<u64>,
    pub restore_scroll: f64,
    pub select_after: Vec<PathBuf>,
    pub space_text: String,
}

pub struct Shared {
    pub thumbs: Rc<Thumbs>,
    pub thumbs_on: Rc<std::cell::Cell<bool>>,
}

pub fn new_table(
    cfg: &Config,
    model: DirModel,
    mode: TableMode,
    shown: &[u8],
    sort: SortSpec,
) -> DirTable {
    let mut t = Table::new(columns(mode, shown), model)
        .multi(true)
        .single_click(cfg.explorer.single_click)
        .reorderable(mode == TableMode::Details)
        .drag_source(mode != TableMode::Trash)
        .with_sort(sort.column, sort_dir(sort));
    t.set_grouped(sort.group != Group::None && mode != TableMode::Trash);
    if mode == TableMode::Details {
        t.set_column_order(&full_order(shown));
    }
    t
}

pub struct Spec {
    pub loc: Loc,
    pub view: View,
    pub sort: SortSpec,
    pub shown: Vec<u8>,
    pub show_hidden: bool,
}

impl Pane {
    pub fn build(
        ui: &mut Ui,
        parent: impl Into<WidgetId>,
        cfg: &Config,
        shared: &Shared,
        spec: Spec,
    ) -> Pane {
        let rows = Rc::new(RefCell::new(Rows::new(spec.show_hidden, "")));
        let model = DirModel {
            rows: rows.clone(),
            thumbs: shared.thumbs.clone(),
            thumbs_on: shared.thumbs_on.clone(),
        };
        let holder = ui.add(
            parent,
            Container::new(),
            Layout::column().align(Align::Stretch).grow(1.0),
        );
        ui.accept_drops(holder, &[URI_LIST]);
        ui.accept_drop_actions(holder, DragActions::ALL, DragAction::Move);
        let mode = TableMode::of(spec.view, spec.loc == Loc::Trash);
        let table = ui.add(
            holder,
            new_table(cfg, model.clone(), mode, &spec.shown, spec.sort),
            Layout::default().grow(1.0),
        );
        let grid = ui.add(
            holder,
            IconGrid::new(model).drag_source(true),
            Layout::default().grow(1.0),
        );
        let pane = Pane {
            holder,
            table,
            grid,
            view: spec.view,
            mode,
            shown: spec.shown,
            rows,
            history: vec![spec.loc.clone()],
            loc: spec.loc,
            hpos: 0,
            sort: spec.sort,
            show_hidden: spec.show_hidden,
            rev: 0,
            stop: Arc::new(AtomicBool::new(false)),
            watcher: None,
            loaded: false,
            pending: Vec::new(),
            restore_keys: Vec::new(),
            restore_scroll: 0.0,
            select_after: Vec::new(),
            space_text: String::new(),
        };
        pane.show_view(ui);
        pane
    }

    pub fn empty_note(&self) -> Option<Empty> {
        if !self.loaded {
            return None;
        }
        Some(if !self.rows.borrow().filter().is_empty() {
            Empty::new("No results")
        } else if self.loc == Loc::Trash {
            Empty::new("The trash is empty")
        } else {
            Empty::new("Folder is empty")
        })
    }

    pub fn show_view(&self, ui: &mut Ui) {
        let icons = self.view == View::Icons;
        ui.set_hidden(self.table.id(), icons);
        ui.set_hidden(self.grid.id(), !icons);
    }

    pub fn view_id(&self) -> WidgetId {
        if self.view == View::Icons {
            self.grid.id()
        } else {
            self.table.id()
        }
    }

    pub fn owns(&self, w: WidgetId) -> bool {
        w == self.table.id() || w == self.grid.id() || w == self.holder.id()
    }
}
