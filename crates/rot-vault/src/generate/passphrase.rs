use zeroize::Zeroizing;

use super::charset::{DIGITS, symbols};
use super::random;
use super::recipe::{Recipe, Separator, WordCase};
use super::words;

const MAX_WORDS: u32 = 64;
const MAX_EXTRAS: u32 = 16;

fn gap_chars(r: &Recipe) -> Result<Vec<char>, String> {
    let digits = || DIGITS.chars();
    let syms = || symbols(r.symbol_set).chars();
    let set: Vec<char> = match &r.separator {
        Separator::Text(_) => Vec::new(),
        Separator::Digit => digits().collect(),
        Separator::Symbol => syms().collect(),
        Separator::DigitOrSymbol => digits().chain(syms()).collect(),
    };
    if !matches!(r.separator, Separator::Text(_) | Separator::Digit) && syms().next().is_none() {
        return Err("Choose a symbol set to use symbols.".into());
    }
    Ok(set)
}

fn check(r: &Recipe) -> Result<(), String> {
    if r.words == 0 || r.words > MAX_WORDS {
        return Err(format!(
            "The number of words must be from 1 to {MAX_WORDS}."
        ));
    }
    if r.add_digits > MAX_EXTRAS || r.add_symbols > MAX_EXTRAS {
        return Err(format!(
            "At most {MAX_EXTRAS} digits or symbols can be added."
        ));
    }
    if r.add_symbols > 0 && symbols(r.symbol_set).is_empty() {
        return Err("Choose a symbol set to add symbols.".into());
    }
    Ok(())
}

fn styled(word: &str, case: WordCase) -> Result<String, String> {
    let title = |w: &str| {
        let mut chars = w.chars();
        match chars.next() {
            Some(first) => first
                .to_uppercase()
                .chain(chars.flat_map(char::to_lowercase))
                .collect(),
            None => String::new(),
        }
    };
    Ok(match case {
        WordCase::Lower => word.to_lowercase(),
        WordCase::Upper => word.to_uppercase(),
        WordCase::Title => title(word),
        WordCase::Random => {
            if random::below(2)? == 0 {
                word.to_lowercase()
            } else {
                title(word)
            }
        }
    })
}

pub fn generate(r: &Recipe) -> Result<Zeroizing<String>, String> {
    check(r)?;
    let list = words::load(&r.word_list)?;
    let gap = gap_chars(r)?;
    let n = r.words as usize;
    let mut chosen: Vec<String> = Vec::with_capacity(n);
    for _ in 0..n {
        let i = random::below(list.len())?;
        let w = list.get(i).ok_or("nothing to choose from")?;
        chosen.push(styled(w, r.case)?);
    }
    let mut slots: Vec<String> = vec![String::new(); n + 1];
    let syms: Vec<char> = symbols(r.symbol_set).chars().collect();
    let digits: Vec<char> = DIGITS.chars().collect();
    for (count, set) in [(r.add_digits, &digits), (r.add_symbols, &syms)] {
        for _ in 0..count {
            let slot = random::below(n + 1)?;
            let c = random::pick(set)?;
            if let Some(s) = slots.get_mut(slot) {
                s.push(c);
            }
        }
    }
    let mut out = Zeroizing::new(String::new());
    for (i, word) in chosen.iter().enumerate() {
        if i == 0 {
            out.push_str(slots.first().map_or("", String::as_str));
        } else {
            match &r.separator {
                Separator::Text(t) => out.push_str(t),
                _ => out.push(random::pick(&gap)?),
            }
        }
        out.push_str(word);
        out.push_str(slots.get(i + 1).map_or("", String::as_str));
    }
    Ok(out)
}

pub fn entropy(r: &Recipe) -> Result<f64, String> {
    check(r)?;
    let list = words::load(&r.word_list)?;
    let gap = gap_chars(r)?;
    let n = f64::from(r.words);
    let mut bits = n * (list.len() as f64).log2();
    if !gap.is_empty() {
        bits += (n - 1.0) * (gap.len() as f64).log2();
    }
    if r.case == WordCase::Random {
        bits += n;
    }
    let place = (n + 1.0).log2();
    bits += f64::from(r.add_digits) * (place + (DIGITS.len() as f64).log2());
    if r.add_symbols > 0 {
        bits += f64::from(r.add_symbols)
            * (place + (symbols(r.symbol_set).chars().count() as f64).log2());
    }
    Ok(bits)
}
