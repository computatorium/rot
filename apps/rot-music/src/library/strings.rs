use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StrId(pub u32);

#[derive(Clone, Debug)]
pub struct Strings {
    blob: String,
    offsets: Vec<u32>,
}

impl Default for Strings {
    fn default() -> Strings {
        Strings {
            blob: String::new(),
            offsets: vec![0, 0],
        }
    }
}

impl Strings {
    pub fn from_parts(blob: String, offsets: Vec<u32>) -> Option<Strings> {
        let ok = offsets.first() == Some(&0)
            && offsets.len() >= 2
            && offsets.windows(2).all(|w| match w {
                [a, b] => a <= b && blob.is_char_boundary(*b as usize),
                _ => false,
            })
            && offsets.last().copied() == u32::try_from(blob.len()).ok();
        ok.then_some(Strings { blob, offsets })
    }

    pub fn get(&self, id: StrId) -> &str {
        let i = id.0 as usize;
        match (self.offsets.get(i), self.offsets.get(i + 1)) {
            (Some(a), Some(b)) => self.blob.get(*a as usize..*b as usize).unwrap_or(""),
            _ => "",
        }
    }

    pub fn count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    pub fn blob(&self) -> &str {
        &self.blob
    }

    pub fn offsets(&self) -> &[u32] {
        &self.offsets
    }
}

pub struct Interner {
    map: HashMap<Box<str>, StrId>,
    blob: String,
    offsets: Vec<u32>,
}

impl Default for Interner {
    fn default() -> Interner {
        Interner {
            map: HashMap::new(),
            blob: String::new(),
            offsets: vec![0, 0],
        }
    }
}

impl Interner {
    pub fn new() -> Interner {
        Interner::default()
    }

    pub fn put(&mut self, s: &str) -> StrId {
        if s.is_empty() {
            return StrId(0);
        }
        if let Some(id) = self.map.get(s) {
            return *id;
        }
        let id = StrId(u32::try_from(self.offsets.len().saturating_sub(1)).unwrap_or(0));
        self.blob.push_str(s);
        self.offsets
            .push(u32::try_from(self.blob.len()).unwrap_or(u32::MAX));
        self.map.insert(s.into(), id);
        id
    }

    pub fn finish(self) -> Strings {
        Strings {
            blob: self.blob,
            offsets: self.offsets,
        }
    }
}
