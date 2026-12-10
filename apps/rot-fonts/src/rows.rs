use rot_ui::{Cell, TableModel};

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub key: u64,
    pub cells: Vec<String>,
    pub marks: Vec<std::ops::Range<usize>>,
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
        let Some(r) = self.rows.get(row) else {
            return Cell::text("");
        };
        let cell = Cell::text(r.cells.get(column).map_or("", String::as_str));
        if column == 0 {
            cell.marks(r.marks.clone())
        } else {
            cell
        }
    }
}
