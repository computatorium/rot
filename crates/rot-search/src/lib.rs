use std::ops::Range;
use std::sync::OnceLock;

const SYNONYMS: &str = include_str!("../data/synonyms.toml");
const PHRASE_MAX: usize = 3;
const TYPO_MIN_LETTERS: usize = 5;

const EXACT: u32 = 100;
const PREFIX: u32 = 80;
const SYNONYM: u32 = 55;
const TYPO: u32 = 35;
const WHOLE_TITLE: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Title,
    Keywords,
    Description,
    Crumb,
}

impl Field {
    fn weight(self) -> u32 {
        match self {
            Field::Title => 8,
            Field::Keywords => 5,
            Field::Description => 3,
            Field::Crumb => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: u32,
    pub score: u32,
    pub title: Vec<Range<usize>>,
}

fn base(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => 'c',
        'ď' | 'đ' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĺ' | 'ļ' | 'ľ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        other => other,
    }
}

fn fold(c: char) -> char {
    base(c.to_lowercase().next().unwrap_or(c))
}

fn words(text: &str) -> Vec<(String, Range<usize>)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            if cur.is_empty() {
                start = i;
            }
            cur.push(fold(c));
        } else if !cur.is_empty() {
            out.push((std::mem::take(&mut cur), start..i));
        }
    }
    if !cur.is_empty() {
        out.push((cur, start..text.len()));
    }
    out
}

fn near(a: &str, b: &str) -> bool {
    let mut i = a.chars();
    let mut j = b.chars();
    loop {
        let (before_a, before_b) = (i.clone(), j.clone());
        match (i.next(), j.next()) {
            (None, None) => return true,
            (Some(_), None) => return i.next().is_none(),
            (None, Some(_)) => return j.next().is_none(),
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                let swapped = {
                    let (mut p, mut q) = (i.clone(), j.clone());
                    p.next() == Some(y) && q.next() == Some(x) && p.eq(q)
                };
                return i.clone().eq(j.clone())
                    || i.eq(before_b)
                    || before_a.eq(j)
                    || swapped;
            }
        }
    }
}

fn head(word: &str, letters: usize) -> &str {
    match word.char_indices().nth(letters) {
        Some((at, _)) => word.get(..at).unwrap_or(word),
        None => word,
    }
}

struct Synonyms {
    phrases: Vec<(Vec<String>, Vec<String>)>,
}

fn synonyms() -> &'static Synonyms {
    static S: OnceLock<Synonyms> = OnceLock::new();
    S.get_or_init(|| {
        let table: toml::Table = toml::from_str(SYNONYMS).unwrap_or_default();
        let phrases = table
            .get("synonyms")
            .and_then(toml::Value::as_table)
            .map(|t| {
                t.iter()
                    .map(|(k, v)| {
                        let key = words(k).into_iter().map(|w| w.0).collect();
                        let to = v
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(toml::Value::as_str)
                                    .flat_map(|s| words(s).into_iter().map(|w| w.0))
                                    .collect()
                            })
                            .unwrap_or_default();
                        (key, to)
                    })
                    .collect()
            })
            .unwrap_or_default();
        Synonyms { phrases }
    })
}

struct Word {
    field: Field,
    text: String,
    range: Range<usize>,
}

struct Entry {
    id: u32,
    title: bool,
    title_words: usize,
    words: Vec<Word>,
}

#[derive(Default)]
pub struct Index {
    entries: Vec<Entry>,
}

struct Term {
    typed: Vec<String>,
    also: Vec<String>,
}

fn terms(query: &str) -> Vec<Term> {
    let typed: Vec<String> = words(query).into_iter().map(|w| w.0).collect();
    let syn = synonyms();
    let mut out = Vec::new();
    let mut at = 0;
    while at < typed.len() {
        let mut taken = 1;
        let mut also: Vec<String> = Vec::new();
        for len in (1..=PHRASE_MAX.min(typed.len() - at)).rev() {
            let Some(slice) = typed.get(at..at + len) else {
                continue;
            };
            if let Some((_, to)) = syn.phrases.iter().find(|(k, _)| k.as_slice() == slice) {
                also = to.clone();
                taken = len;
                break;
            }
        }
        let own = typed
            .get(at..at + taken)
            .map(<[String]>::to_vec)
            .unwrap_or_default();
        out.push(Term { typed: own, also });
        at += taken;
    }
    out
}

impl Index {
    pub fn new() -> Index {
        Index::default()
    }

    pub fn add<'a>(&mut self, id: u32, parts: impl IntoIterator<Item = (Field, &'a str)>) {
        let mut entry = Entry {
            id,
            title: false,
            title_words: 0,
            words: Vec::new(),
        };
        for (field, text) in parts {
            let first_title = field == Field::Title && !entry.title;
            if first_title {
                entry.title = true;
            }
            for (w, range) in words(text) {
                if first_title {
                    entry.title_words += 1;
                }
                entry.words.push(Word {
                    field,
                    text: w,
                    range,
                });
            }
        }
        self.entries.push(entry);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn search(&self, query: &str) -> Vec<Hit> {
        let terms = terms(query);
        if terms.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(usize, Hit)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(order, e)| Some((order, score(e, &terms)?)))
            .collect();
        hits.sort_by(|(oa, a), (ob, b)| b.score.cmp(&a.score).then(oa.cmp(ob)));
        hits.into_iter().map(|(_, h)| h).collect()
    }
}

fn quality(typed: &str, word: &str, last: bool) -> u32 {
    let letters = typed.chars().count();
    if word == typed {
        EXACT
    } else if word.starts_with(typed) && (last || letters > 1) {
        PREFIX
    } else if letters >= TYPO_MIN_LETTERS
        && (near(typed, word) || near(typed, head(word, letters)))
    {
        TYPO
    } else {
        0
    }
}

fn score(e: &Entry, terms: &[Term]) -> Option<Hit> {
    let mut total = 0;
    let mut title: Vec<Range<usize>> = Vec::new();
    let mut title_terms = 0;
    for (n, term) in terms.iter().enumerate() {
        let last = n + 1 == terms.len();
        let mut best = 0;
        let mut in_title = false;
        for w in &e.words {
            let mut q = term
                .typed
                .iter()
                .map(|t| quality(t, &w.text, last))
                .max()
                .unwrap_or(0);
            if q == 0
                && term
                    .also
                    .iter()
                    .any(|a| quality(a, &w.text, true) >= PREFIX)
            {
                q = SYNONYM;
            }
            let s = q * w.field.weight();
            if w.field == Field::Title && q >= PREFIX {
                in_title = true;
                if !title.contains(&w.range) {
                    title.push(w.range.clone());
                }
            }
            best = best.max(s);
        }
        if best == 0 {
            return None;
        }
        if in_title {
            title_terms += 1;
        }
        total += best;
    }
    if e.title && title_terms == terms.len() && e.title_words == terms.len() {
        total += WHOLE_TITLE * Field::Title.weight();
    }
    title.sort_by_key(|r| r.start);
    Some(Hit {
        id: e.id,
        score: total,
        title,
    })
}
