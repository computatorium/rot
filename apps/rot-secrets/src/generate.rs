use std::path::PathBuf;

use rot_sys::secret::Secret;
use zeroize::Zeroizing;

use crate::config::Generator;

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &str = "0123456789";
const SYMBOLS: &str = "!@#$%^&*()-_=+[]{};:,.?/~";
const AMBIGUOUS: &str = "l1IO0o|";
const BUILTIN_WORDS: &str = include_str!("../data/words.txt");
const WORD_LIMIT: u64 = 8 << 20;
const MIN_WORDS: usize = 1024;
const WORD_MIN: usize = 4;
const WORD_MAX: usize = 9;

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub length: usize,
    pub lower: bool,
    pub upper: bool,
    pub digits: bool,
    pub symbols: bool,
    pub exclude_ambiguous: bool,
    pub passphrase: bool,
    pub words: usize,
    pub separator: String,
    pub wordlist: PathBuf,
}

impl Spec {
    pub fn from_config(g: &Generator) -> Spec {
        Spec {
            length: g.length as usize,
            lower: g.lower,
            upper: g.upper,
            digits: g.digits,
            symbols: g.symbols,
            exclude_ambiguous: g.exclude_ambiguous,
            passphrase: g.passphrase,
            words: g.words as usize,
            separator: g.separator.clone(),
            wordlist: PathBuf::from(&g.wordlist),
        }
    }
}

fn below(n: usize) -> Result<usize, String> {
    if n == 0 {
        return Err("nothing to choose from".into());
    }
    let n = n as u64;
    let limit = u64::MAX - (u64::MAX % n);
    loop {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).map_err(|e| format!("no random numbers: {e}"))?;
        let v = u64::from_le_bytes(b);
        if v < limit {
            return Ok((v % n) as usize);
        }
    }
}

fn pick<T: Copy>(items: &[T]) -> Result<T, String> {
    let i = below(items.len())?;
    items
        .get(i)
        .copied()
        .ok_or_else(|| "nothing to choose from".to_string())
}

fn classes(spec: &Spec) -> Vec<Vec<char>> {
    [
        (spec.lower, LOWER),
        (spec.upper, UPPER),
        (spec.digits, DIGITS),
        (spec.symbols, SYMBOLS),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, set)| {
        set.chars()
            .filter(|c| !(spec.exclude_ambiguous && AMBIGUOUS.contains(*c)))
            .collect()
    })
    .collect()
}

fn characters(spec: &Spec) -> Result<Secret, String> {
    let sets = classes(spec);
    if sets.is_empty() {
        return Err("Choose at least one kind of character.".into());
    }
    if spec.length < sets.len() {
        return Err(format!(
            "The length must be at least {} to use every chosen kind of character.",
            sets.len()
        ));
    }
    let all: Vec<char> = sets.iter().flatten().copied().collect();
    let mut out: Zeroizing<Vec<char>> = Zeroizing::new(Vec::with_capacity(spec.length));
    for set in &sets {
        out.push(pick(set)?);
    }
    while out.len() < spec.length {
        out.push(pick(&all)?);
    }
    for i in (1..out.len()).rev() {
        let j = below(i + 1)?;
        out.swap(i, j);
    }
    Ok(Secret::new(out.iter().collect()))
}

fn words(spec: &Spec) -> Result<Secret, String> {
    let text = if spec.wordlist.as_os_str().is_empty() {
        BUILTIN_WORDS.to_owned()
    } else {
        rot_sys::fsutil::read_capped(&spec.wordlist, WORD_LIMIT).map_err(|e| {
            format!(
                "Cannot read the word list {}: {e:#}",
                spec.wordlist.display()
            )
        })?
    };
    let list: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|w| {
            (WORD_MIN..=WORD_MAX).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase())
        })
        .collect();
    if list.len() < MIN_WORDS {
        return Err(format!(
            "The word list {} has too few usable words.",
            spec.wordlist.display()
        ));
    }
    let mut out = Zeroizing::new(String::new());
    for n in 0..spec.words {
        if n > 0 {
            out.push_str(&spec.separator);
        }
        out.push_str(pick(&list)?);
    }
    Ok(Secret::new(out.to_string()))
}

pub fn strength(spec: &Spec) -> String {
    if spec.passphrase {
        return format!("{} words", spec.words);
    }
    let pool: usize = classes(spec).iter().map(Vec::len).sum();
    if pool < 2 {
        return String::new();
    }
    let bits = spec.length as f64 * (pool as f64).log2();
    format!("About {} bits of entropy", bits as u32)
}

pub fn generate(spec: &Spec) -> Result<Secret, String> {
    if spec.passphrase {
        words(spec)
    } else {
        characters(spec)
    }
}
