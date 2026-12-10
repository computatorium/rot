use std::ops::Range;

pub use rot_search::Field;

#[derive(Default)]
pub struct Finder {
    index: rot_search::Index,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub item: usize,
    pub marks: Vec<Range<usize>>,
}

impl Finder {
    pub fn new() -> Finder {
        Finder::default()
    }

    pub fn add<'a>(&mut self, parts: impl IntoIterator<Item = (Field, &'a str)>) -> usize {
        let item = self.index.len();
        self.index.add(item as u32, parts);
        item
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn is_query(query: &str) -> bool {
        !query.trim().is_empty()
    }

    pub fn run(&self, query: &str) -> Vec<Found> {
        if !Finder::is_query(query) {
            return (0..self.index.len())
                .map(|item| Found {
                    item,
                    marks: Vec::new(),
                })
                .collect();
        }
        self.index
            .search(query)
            .into_iter()
            .map(|h| Found {
                item: h.id as usize,
                marks: h.title,
            })
            .collect()
    }
}
