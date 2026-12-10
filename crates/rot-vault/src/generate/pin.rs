use std::collections::HashSet;
use std::sync::OnceLock;

use zeroize::Zeroizing;

use super::random;
use super::recipe::Recipe;

pub const MIN_LENGTH: u32 = 4;
pub const MAX_LENGTH: u32 = 12;
const SLOTS: usize = MAX_LENGTH as usize + 1;
const DAYS: [u64; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const MAX_PERIOD: u64 = 3;

static TRIVIAL: [OnceLock<HashSet<u64>>; SLOTS] = [const { OnceLock::new() }; SLOTS];

fn length(r: &Recipe) -> Result<usize, String> {
    if (MIN_LENGTH..=MAX_LENGTH).contains(&r.length) {
        Ok(r.length as usize)
    } else {
        Err(format!(
            "A PIN is from {MIN_LENGTH} to {MAX_LENGTH} digits long."
        ))
    }
}

fn pow10(n: usize) -> u64 {
    10u64.saturating_pow(n as u32)
}

fn build(n: usize) -> HashSet<u64> {
    let mut set = HashSet::new();
    for p in 1..=MAX_PERIOD.min(n as u64 - 1) {
        for block in 0..pow10(p as usize) {
            let mut v = 0u64;
            for i in 0..n {
                let digit = (block / pow10(p as usize - 1 - i % p as usize)) % 10;
                v = v * 10 + digit;
            }
            set.insert(v);
        }
    }
    if n <= 10 {
        for start in 0..=(10 - n as u64) {
            set.insert((0..n as u64).fold(0, |v, i| v * 10 + start + i));
            let hi = start + n as u64 - 1;
            set.insert((0..n as u64).fold(0, |v, i| v * 10 + hi - i));
        }
    }
    let month_days: Vec<(u64, u64)> = DAYS
        .iter()
        .enumerate()
        .flat_map(|(m, days)| (1..=*days).map(move |d| (m as u64 + 1, d)))
        .collect();
    match n {
        4 => {
            for (m, d) in &month_days {
                set.insert(d * 100 + m);
                set.insert(m * 100 + d);
            }
            set.extend(1900..=2099);
        }
        6 => {
            for yy in 0..100 {
                for (m, d) in &month_days {
                    set.insert((d * 100 + m) * 100 + yy);
                    set.insert((m * 100 + d) * 100 + yy);
                    set.insert(yy * 10000 + m * 100 + d);
                }
            }
        }
        8 => {
            for y in 1900..=2099 {
                for (m, d) in &month_days {
                    set.insert((d * 100 + m) * 10000 + y);
                    set.insert((m * 100 + d) * 10000 + y);
                    set.insert(y * 10000 + m * 100 + d);
                }
            }
        }
        _ => {}
    }
    set
}

fn trivial(n: usize) -> Option<&'static HashSet<u64>> {
    TRIVIAL.get(n).map(|cell| cell.get_or_init(|| build(n)))
}

pub fn generate(r: &Recipe) -> Result<Zeroizing<String>, String> {
    let n = length(r)?;
    let avoid = if r.avoid_trivial_pin {
        trivial(n)
    } else {
        None
    };
    loop {
        let mut digits: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(n));
        for _ in 0..n {
            digits.push(random::below(10)? as u8);
        }
        let value = digits.iter().fold(0u64, |v, d| v * 10 + u64::from(*d));
        if avoid.is_some_and(|set| set.contains(&value)) {
            continue;
        }
        return Ok(Zeroizing::new(
            digits.iter().map(|d| char::from(b'0' + *d)).collect(),
        ));
    }
}

pub fn entropy(r: &Recipe) -> Result<f64, String> {
    let n = length(r)?;
    let total = pow10(n);
    let excluded = if r.avoid_trivial_pin {
        trivial(n).map_or(0, |s| s.len() as u64)
    } else {
        0
    };
    Ok(((total - excluded) as f64).log2())
}
