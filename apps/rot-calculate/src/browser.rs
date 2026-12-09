use std::borrow::Cow;

use rot_ui::{
    Align, Button, ButtonRole, Cell, Column, ColumnWidth, Container, DialogButton, DialogLogic,
    DialogSpec, DialogWidth, Event, Finish, Id, Layout, LogicOut, SearchField, Space, Table,
    TableModel, Ui, WidgetId,
};

use rot_calculate::units::UnitRow;

const CLOSE: u32 = 0;

struct Rows {
    all: Vec<UnitRow>,
    shown: Vec<usize>,
}

impl Rows {
    fn filter(&mut self, needle: &str) {
        let needle = needle.trim().to_lowercase();
        self.shown = (0..self.all.len())
            .filter(|i| {
                self.all.get(*i).is_some_and(|r| {
                    needle.is_empty()
                        || r.name.to_lowercase().contains(&needle)
                        || r.aliases.to_lowercase().contains(&needle)
                        || r.dimension.to_lowercase().contains(&needle)
                })
            })
            .collect();
    }
}

impl TableModel for Rows {
    fn len(&self) -> usize {
        self.shown.len()
    }

    fn key(&self, row: usize) -> u64 {
        self.shown.get(row).copied().unwrap_or(0) as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some(r) = self.shown.get(row).and_then(|i| self.all.get(*i)) else {
            return Cell::default();
        };
        let text: Cow<'_, str> = match column {
            0 => Cow::Borrowed(&r.name),
            1 => Cow::Borrowed(&r.aliases),
            2 => Cow::Borrowed(&r.dimension),
            _ => Cow::Borrowed(r.prefixes),
        };
        Cell::text(text)
    }
}

struct Browser {
    rows: Option<Vec<UnitRow>>,
    search: Option<Id<SearchField>>,
    table: Option<Id<Table<Rows>>>,
}

impl DialogLogic for Browser {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        let column = ui.add(
            body,
            Container::new(),
            Layout::column().align(Align::Stretch).gap(Space::Sm),
        );
        let search = ui.add(
            column,
            SearchField::new().placeholder("Search the units"),
            Layout::default(),
        );
        let mut model = Rows {
            all: self.rows.take().unwrap_or_default(),
            shown: Vec::new(),
        };
        model.filter("");
        let table = ui.add(
            column,
            Table::new(
                vec![
                    Column::new("Unit").chars(14.0),
                    Column::new("Also written").width(ColumnWidth::Fr(1.0)),
                    Column::new("Dimension").chars(12.0),
                    Column::new("Prefixes").chars(10.0),
                ],
                model,
            )
            .visible_rows(14),
            Layout::default().grow(1.0),
        );
        ui.set_focus(Some(search.id()));
        self.search = Some(search);
        self.table = Some(table);
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        let (Some(search), Some(table)) = (self.search, self.table) else {
            return LogicOut::Pass;
        };
        match e {
            Event::Changed(w) if *w == search.id() => {
                let needle = ui
                    .get(search)
                    .map(|s| s.value().to_string())
                    .unwrap_or_default();
                ui.update(table, |t| {
                    t.update(|m| m.filter(&needle));
                    true
                });
                LogicOut::Handled
            }
            _ => LogicOut::Pass,
        }
    }

    fn finish(&mut self, _ui: &mut Ui, _button: u32) -> Finish {
        Finish::Close(Vec::new())
    }
}

pub fn units_dialog(rows: Vec<UnitRow>) -> DialogSpec {
    DialogSpec::with_logic(
        "Units",
        Box::new(Browser {
            rows: Some(rows),
            search: None,
            table: None,
        }),
    )
    .width(DialogWidth::Wide)
    .button(DialogButton::new(CLOSE, "Close", ButtonRole::Cancel))
}
