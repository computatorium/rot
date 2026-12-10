use std::fmt;

use zeroize::Zeroizing;

use super::charset::{DIGITS, LOWER, SYMBOLS_ASCII, UPPER};
use super::random;
use super::recipe::Recipe;

const MAX_CHARS: usize = 1024;
const BRACKETS: &str = "()[]{}<>";
const PUNCTUATION: &str = ",.;:";
const VOWELS: &str = "aeiou";
const CONSONANTS: &str = "bcdfghjklmnpqrstvwxyz";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternError {
    pub position: usize,
    pub message: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pattern, position {}: {}", self.position, self.message)
    }
}

fn error(position: usize, message: &str) -> PatternError {
    PatternError {
        position,
        message: message.to_string(),
    }
}

fn join(parts: &[&str]) -> Vec<char> {
    parts.iter().flat_map(|p| p.chars()).collect()
}

fn upper_of(s: &str) -> String {
    s.to_uppercase()
}

fn latin1() -> Vec<char> {
    (0xA1u32..=0xFF)
        .filter(|c| *c != 0xAD)
        .filter_map(char::from_u32)
        .collect()
}

fn placeholder(c: char) -> Option<Vec<char>> {
    let hex = "0123456789abcdef";
    Some(match c {
        'a' => join(&[LOWER, DIGITS]),
        'A' => join(&[UPPER, LOWER, DIGITS]),
        'U' => join(&[UPPER, DIGITS]),
        'd' => join(&[DIGITS]),
        'h' => join(&[hex]),
        'H' => join(&[&upper_of(hex)]),
        'l' => join(&[LOWER]),
        'L' => join(&[UPPER, LOWER]),
        'u' => join(&[UPPER]),
        'p' => join(&[PUNCTUATION]),
        'b' => join(&[BRACKETS]),
        's' => join(&[SYMBOLS_ASCII]),
        'S' => join(&[UPPER, LOWER, DIGITS, SYMBOLS_ASCII]),
        'v' => join(&[VOWELS]),
        'V' => join(&[VOWELS, &upper_of(VOWELS)]),
        'Z' => join(&[&upper_of(VOWELS)]),
        'c' => join(&[CONSONANTS]),
        'C' => join(&[CONSONANTS, &upper_of(CONSONANTS)]),
        'z' => join(&[&upper_of(CONSONANTS)]),
        'x' => latin1(),
        _ => return None,
    })
}

fn custom_set(src: &[char], open: usize) -> Result<(Vec<char>, usize), PatternError> {
    let mut include: Vec<char> = Vec::new();
    let mut exclude: Vec<char> = Vec::new();
    let mut excluding = false;
    let mut i = open + 1;
    loop {
        let Some(&c) = src.get(i) else {
            return Err(error(open + 1, "the [ is never closed"));
        };
        match c {
            ']' => break,
            '^' if !excluding => excluding = true,
            '\\' => {
                i += 1;
                let Some(&l) = src.get(i) else {
                    return Err(error(i, "a backslash needs a character after it"));
                };
                if excluding {
                    exclude.push(l);
                } else {
                    include.push(l);
                }
            }
            _ => {
                if excluding {
                    exclude.push(c);
                } else {
                    include.push(c);
                }
            }
        }
        i += 1;
    }
    if include.is_empty() {
        include = join(&[UPPER, LOWER, DIGITS, SYMBOLS_ASCII]);
    }
    let mut set: Vec<char> = Vec::new();
    for c in include {
        if !exclude.contains(&c) && !set.contains(&c) {
            set.push(c);
        }
    }
    if set.is_empty() {
        return Err(error(open + 1, "the set is empty"));
    }
    Ok((set, i))
}

pub fn parse(pattern: &str) -> Result<Vec<Vec<char>>, PatternError> {
    let src: Vec<char> = pattern.chars().collect();
    let mut tokens: Vec<Vec<char>> = Vec::new();
    let mut i = 0;
    while let Some(&c) = src.get(i) {
        match c {
            '\\' => {
                i += 1;
                let Some(&l) = src.get(i) else {
                    return Err(error(i, "a backslash needs a character after it"));
                };
                tokens.push(vec![l]);
            }
            '[' => {
                let (set, close) = custom_set(&src, i)?;
                tokens.push(set);
                i = close;
            }
            '{' => {
                let mut j = i + 1;
                let mut count: usize = 0;
                let mut any = false;
                while let Some(d) = src.get(j).and_then(|c| c.to_digit(10)) {
                    count = count.saturating_mul(10).saturating_add(d as usize);
                    any = true;
                    j += 1;
                }
                if !any || src.get(j) != Some(&'}') {
                    return Err(error(i + 1, "a repeat is written {number}"));
                }
                let Some(last) = tokens.last().cloned() else {
                    return Err(error(i + 1, "there is nothing to repeat"));
                };
                if count == 0 {
                    return Err(error(i + 1, "the repeat count must be at least 1"));
                }
                if tokens.len().saturating_add(count) > MAX_CHARS {
                    return Err(error(i + 1, "the pattern is too long"));
                }
                for _ in 1..count {
                    tokens.push(last.clone());
                }
                i = j;
            }
            '}' | ']' => return Err(error(i + 1, "unexpected closing bracket")),
            _ => tokens.push(placeholder(c).unwrap_or_else(|| vec![c])),
        }
        i += 1;
    }
    if tokens.is_empty() {
        return Err(error(1, "the pattern is empty"));
    }
    if tokens.len() > MAX_CHARS {
        return Err(error(1, "the pattern is too long"));
    }
    Ok(tokens)
}

fn parsed(r: &Recipe) -> Result<Vec<Vec<char>>, String> {
    parse(&r.pattern).map_err(|e| e.to_string())
}

pub fn generate(r: &Recipe) -> Result<Zeroizing<String>, String> {
    let tokens = parsed(r)?;
    let mut out: Zeroizing<Vec<char>> = Zeroizing::new(Vec::with_capacity(tokens.len()));
    for t in &tokens {
        out.push(random::pick(t)?);
    }
    if r.permute {
        random::shuffle(&mut out)?;
    }
    Ok(Zeroizing::new(out.iter().collect()))
}

pub fn entropy(r: &Recipe) -> Result<f64, String> {
    let tokens = parsed(r)?;
    let mut bits: f64 = tokens.iter().map(|t| (t.len() as f64).log2()).sum();
    if r.permute {
        let mut groups: Vec<(&Vec<char>, usize)> = Vec::new();
        for t in &tokens {
            match groups.iter_mut().find(|(g, _)| *g == t) {
                Some((_, n)) => *n += 1,
                None => groups.push((t, 1)),
            }
        }
        let ln_fact = |n: usize| (2..=n).map(|i| (i as f64).log2()).sum::<f64>();
        bits += ln_fact(tokens.len()) - groups.iter().map(|(_, n)| ln_fact(*n)).sum::<f64>();
    }
    Ok(bits)
}
