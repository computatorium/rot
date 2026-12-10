use std::borrow::Cow;

use rot_ui::{
    Align, Button, ButtonRole, Cell, Column, ColumnWidth, Container, DialogButton, DialogLogic,
    DialogSpec, DialogWidth, Event, Field, Finder, Finish, Found, Id, Layout, LogicOut,
    SearchField, Space, Table, TableModel, Ui, WidgetId,
};

use rot_calculate::units::UnitRow;

const CLOSE: u32 = 0;

struct Rows {
    all: Vec<UnitRow>,
    finder: Finder,
    shown: Vec<Found>,
}

impl Rows {
    fn new(all: Vec<UnitRow>) -> Rows {
        let mut finder = Finder::new();
        for r in &all {
            finder.add([
                (Field::Title, r.name.as_str()),
                (Field::Keywords, r.aliases.as_str()),
                (Field::Description, r.dimension.as_str()),
            ]);
        }
        let mut rows = Rows {
            all,
            finder,
            shown: Vec::new(),
        };
        rows.filter("");
        rows
    }

    fn filter(&mut self, needle: &str) {
        self.shown = self.finder.run(needle);
    }
}

impl TableModel for Rows {
    fn len(&self) -> usize {
        self.shown.len()
    }

    fn key(&self, row: usize) -> u64 {
        self.shown.get(row).map_or(0, |f| f.item as u64)
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        let Some((f, r)) = self
            .shown
            .get(row)
            .and_then(|f| self.all.get(f.item).map(|r| (f, r)))
        else {
            return Cell::default();
        };
        let text: Cow<'_, str> = match column {
            0 => Cow::Borrowed(&r.name),
            1 => Cow::Borrowed(&r.aliases),
            2 => Cow::Borrowed(&r.dimension),
            _ => Cow::Borrowed(r.prefixes),
        };
        let cell = Cell::text(text);
        if column == 0 {
            cell.marks(f.marks.clone())
        } else {
            cell
        }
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
            SearchField::new().placeholder("Search units..."),
            Layout::default(),
        );
        let model = Rows::new(self.rows.take().unwrap_or_default());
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
