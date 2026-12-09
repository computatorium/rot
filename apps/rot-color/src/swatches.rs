use rot_ui::{Cell, Image, Rgba, TableModel};

use crate::palette::Swatch;

const SIDE: u32 = 16;
const EDGE: u32 = 1;

pub struct Swatches {
    items: Vec<Swatch>,
    images: Vec<Option<Image>>,
    edge: Rgba,
}

fn picture(c: Rgba, edge: Rgba) -> Option<Image> {
    let mut data = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let border = x < EDGE || y < EDGE || x >= SIDE - EDGE || y >= SIDE - EDGE;
            let p = if border { edge } else { c };
            data.extend_from_slice(&[p.r, p.g, p.b, p.a]);
        }
    }
    Image::from_rgba(SIDE, SIDE, data).ok()
}

impl Swatches {
    pub fn new(edge: Rgba) -> Swatches {
        Swatches {
            items: Vec::new(),
            images: Vec::new(),
            edge,
        }
    }

    pub fn set(&mut self, items: Vec<Swatch>) {
        self.images = items.iter().map(|s| picture(s.color, self.edge)).collect();
        self.items = items;
    }

    pub fn color(&self, key: u64) -> Option<Rgba> {
        self.items
            .get(usize::try_from(key).ok()?)
            .map(|s| s.color)
    }
}

impl TableModel for Swatches {
    fn len(&self) -> usize {
        self.items.len()
    }

    fn key(&self, row: usize) -> u64 {
        row as u64
    }

    fn cell(&self, row: usize, column: usize) -> Cell<'_> {
        match self.items.get(row) {
            Some(s) if column == 0 => Cell::text(s.label()),
            Some(s) => Cell::text(s.color.hex()).muted(),
            None => Cell::text(""),
        }
    }

    fn thumbnail(&self, row: usize) -> Option<Image> {
        self.images.get(row).cloned().flatten()
    }
}
