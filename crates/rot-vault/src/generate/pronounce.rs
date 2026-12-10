use zeroize::Zeroizing;

use super::charset::DIGITS;
use super::random;
use super::recipe::Recipe;

const CONSONANTS: &str = "bcdfghjkmnprstvz";
const VOWELS: &str = "aeiou";
const BLOCK: usize = 6;
pub const MAX_GROUPS: u32 = 8;

fn groups(r: &Recipe) -> Result<usize, String> {
    if (1..=MAX_GROUPS).contains(&r.groups) {
        Ok(r.groups as usize)
    } else {
        Err(format!(
            "The number of groups must be from 1 to {MAX_GROUPS}."
        ))
    }
}

fn set_at(position: usize) -> Vec<char> {
    if position.is_multiple_of(2) {
        CONSONANTS.chars().collect()
    } else {
        VOWELS.chars().collect()
    }
}

pub fn generate(r: &Recipe) -> Result<Zeroizing<String>, String> {
    let total = groups(r)? * BLOCK;
    let mut chars: Zeroizing<Vec<char>> = Zeroizing::new(Vec::with_capacity(total));
    for p in 0..total {
        chars.push(random::pick(&set_at(p))?);
    }
    let digit_at = random::below(total)?;
    let digit = random::pick(&DIGITS.chars().collect::<Vec<_>>())?;
    let skip = random::below(total - 1)?;
    let upper_at = if skip >= digit_at { skip + 1 } else { skip };
    let upper = chars
        .get(upper_at)
        .map(|c| c.to_ascii_uppercase())
        .ok_or("nothing to choose from")?;
    if let Some(c) = chars.get_mut(upper_at) {
        *c = upper;
    }
    if let Some(c) = chars.get_mut(digit_at) {
        *c = digit;
    }
    let mut out = Zeroizing::new(String::with_capacity(total + total / BLOCK));
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && i % BLOCK == 0 {
            out.push('-');
        }
        out.push(*c);
    }
    Ok(out)
}

pub fn entropy(r: &Recipe) -> Result<f64, String> {
    let total = groups(r)? * BLOCK;
    let sizes: Vec<f64> = (0..total).map(|p| set_at(p).len() as f64).collect();
    let all: f64 = sizes.iter().product();
    let without_digit: f64 = sizes.iter().map(|s| all / s).sum();
    let digits = DIGITS.len() as f64;
    Ok((without_digit * digits * (total - 1) as f64).log2())
}
