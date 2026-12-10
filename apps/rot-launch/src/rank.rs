use std::cmp::Reverse;
use std::ops::Range;

use rot_search::{Field, Index};

#[derive(Default)]
pub struct Ranker {
    index: Index,
    titles: Vec<String>,
}

pub struct Ranked {
    pub item: usize,
    pub marks: Vec<Range<usize>>,
}

impl Ranker {
    pub fn add<'a>(&mut self, title: &str, keywords: impl IntoIterator<Item = &'a str>) {
        let id = self.titles.len() as u32;
        let parts = std::iter::once((Field::Title, title))
            .chain(keywords.into_iter().map(|k| (Field::Keywords, k)));
        self.index.add(id, parts);
        self.titles.push(title.to_owned());
    }

    pub fn len(&self) -> usize {
        self.titles.len()
    }

    pub fn rank(&self, query: &str, uses: impl Fn(usize) -> u32) -> Vec<Ranked> {
        let title = |i: usize| self.titles.get(i).map_or("", String::as_str);
        let mut hits = self.index.search(query);
        hits.sort_by(|a, b| {
            let (x, y) = (a.id as usize, b.id as usize);
            b.score
                .cmp(&a.score)
                .then(Reverse(uses(x)).cmp(&Reverse(uses(y))))
                .then(title(x).chars().count().cmp(&title(y).chars().count()))
                .then_with(|| title(x).cmp(title(y)))
        });
        hits.into_iter()
            .map(|h| Ranked {
                item: h.id as usize,
                marks: h.title,
            })
            .collect()
    }
}
