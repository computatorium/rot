use rot_ui::{Cell, TableModel};

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub key: u64,
    pub cells: Vec<String>,
}

#[derive(Default)]
pub struct Rows {
    rows: Vec<Row>,
}

impl Rows {
    pub fn set(&mut self, rows: Vec<Row>) {
        self.rows = rows;
    }
}

impl TableModel for Rows {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.key)
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        Cell::text(
            self.rows
                .get(row)
                .and_then(|r| r.cells.get(column))
                .map_or("", String::as_str),
        )
    }
}
