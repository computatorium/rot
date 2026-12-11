use std::borrow::Cow;

use rot_ui::{Cell, Image, TableModel};

#[derive(Clone, Debug, Default)]
pub struct Swatch {
    pub key: u64,
    pub name: String,
    pub image: Option<Image>,
    pub icon: Option<&'static str>,
}

#[derive(Default)]
pub struct Swatches {
    rows: Vec<Swatch>,
}

impl Swatches {
    pub fn set(&mut self, rows: Vec<Swatch>) {
        self.rows = rows;
    }

    pub fn rows_mut(&mut self) -> &mut Vec<Swatch> {
        &mut self.rows
    }
}

impl TableModel for Swatches {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> u64 {
        self.rows.get(row).map_or(0, |r| r.key)
    }

    fn cell(&self, row: usize, _column: usize) -> Cell<'_> {
        Cell::text(self.rows.get(row).map_or("", |r| r.name.as_str()))
    }

    fn icon(&self, row: usize) -> Option<Cow<'_, str>> {
        self.rows
            .get(row)
            .and_then(|r| r.icon)
            .map(Cow::Borrowed)
    }

    fn thumbnail(&self, row: usize) -> Option<Image> {
        self.rows.get(row).and_then(|r| r.image.clone())
    }
}
