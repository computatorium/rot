use zeroize::Zeroizing;

use super::random;
use super::recipe::{Recipe, Repeats, SymbolSet};

pub const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
pub const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
pub const DIGITS: &str = "0123456789";
pub const SYMBOLS_COMMON: &str = "!@#$%^&*";
pub const SYMBOLS_ASCII: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
pub const SYMBOLS_SAFE: &str = "-_.~";
pub const LOOKALIKE: &str = "0Oo1lI|5S2Z8B";
pub const MAX_LENGTH: u32 = 1024;
const REJECTIONS: usize = 1000;
const NEG: f64 = f64::NEG_INFINITY;

pub fn symbols(set: SymbolSet) -> &'static str {
    match set {
        SymbolSet::Common => SYMBOLS_COMMON,
        SymbolSet::Ascii => SYMBOLS_ASCII,
        SymbolSet::Safe => SYMBOLS_SAFE,
        SymbolSet::None => "",
    }
}

pub struct Class {
    pub chars: Vec<char>,
    pub min: usize,
}

pub struct Plan {
    pub classes: Vec<Class>,
    pub length: usize,
    pub repeats: Repeats,
}

impl Plan {
    pub fn pool(&self) -> Vec<char> {
        self.classes
            .iter()
            .flat_map(|c| c.chars.iter().copied())
            .collect()
    }

    fn class_of(&self) -> Vec<usize> {
        self.classes
            .iter()
            .enumerate()
            .flat_map(|(i, c)| std::iter::repeat_n(i, c.chars.len()))
            .collect()
    }
}

pub fn plan(r: &Recipe) -> Result<Plan, String> {
    if r.length == 0 || r.length > MAX_LENGTH {
        return Err(format!("The length must be from 1 to {MAX_LENGTH}."));
    }
    let skip = |c: char| (r.exclude_lookalike && LOOKALIKE.contains(c)) || r.exclude.contains(c);
    let mut seen: Vec<char> = Vec::new();
    let mut classes: Vec<Class> = Vec::new();
    let mut add = |source: &str, min: u32, on: bool, name: &str| -> Result<(), String> {
        if !on {
            return Ok(());
        }
        let mut chars = Vec::new();
        for c in source.chars() {
            if !skip(c) && !seen.contains(&c) {
                seen.push(c);
                chars.push(c);
            }
        }
        let min = min as usize;
        if chars.is_empty() {
            if min > 0 {
                return Err(format!("No {name} are left to use."));
            }
            return Ok(());
        }
        classes.push(Class { chars, min });
        Ok(())
    };
    add(LOWER, r.lower, r.use_lower, "lower case letters")?;
    add(UPPER, r.upper, r.use_upper, "upper case letters")?;
    add(DIGITS, r.digits, r.use_digits, "digits")?;
    add(symbols(r.symbol_set), r.symbols, r.use_symbols, "symbols")?;
    add(
        &r.custom,
        r.custom_min,
        !r.custom.is_empty(),
        "custom characters",
    )?;
    if classes.is_empty() {
        return Err("Choose at least one kind of character.".into());
    }
    let length = r.length as usize;
    let needed: usize = classes.iter().map(|c| c.min).sum();
    if needed > length {
        return Err(format!(
            "The length must be at least {needed} to hold the minimum counts."
        ));
    }
    let pool: usize = classes.iter().map(|c| c.chars.len()).sum();
    match r.repeats {
        Repeats::Never if pool < length => {
            return Err(format!(
                "Without repeats the length can be at most {pool} for these characters."
            ));
        }
        Repeats::NoAdjacent if pool < 2 && length > 1 => {
            return Err("Adjacent repeats cannot be avoided with one character.".into());
        }
        _ => {}
    }
    if let Some(c) = classes
        .iter()
        .find(|c| r.repeats == Repeats::Never && c.min > c.chars.len())
    {
        return Err(format!(
            "A class needs {} distinct characters but has {}.",
            c.min,
            c.chars.len()
        ));
    }
    Ok(Plan {
        classes,
        length,
        repeats: r.repeats,
    })
}

fn draw(pool: usize, n: usize, repeats: Repeats) -> Result<Vec<usize>, String> {
    let mut out = Vec::with_capacity(n);
    match repeats {
        Repeats::Allow => {
            for _ in 0..n {
                out.push(random::below(pool)?);
            }
        }
        Repeats::NoAdjacent => {
            for _ in 0..n {
                let next = match out.last() {
                    None => random::below(pool)?,
                    Some(&prev) => {
                        let i = random::below(pool - 1)?;
                        if i >= prev { i + 1 } else { i }
                    }
                };
                out.push(next);
            }
        }
        Repeats::Never => {
            let mut all: Vec<usize> = (0..pool).collect();
            for i in 0..n {
                let j = i + random::below(pool - i)?;
                all.swap(i, j);
            }
            all.truncate(n);
            out = all;
        }
    }
    Ok(out)
}

fn satisfied(plan: &Plan, class_of: &[usize], drawn: &[usize]) -> bool {
    let mut counts = vec![0usize; plan.classes.len()];
    for i in drawn {
        if let Some(c) = class_of.get(*i).and_then(|c| counts.get_mut(*c)) {
            *c += 1;
        }
    }
    plan.classes.iter().zip(&counts).all(|(c, n)| *n >= c.min)
}

fn constructive(plan: &Plan) -> Result<Vec<usize>, String> {
    let class_of = plan.class_of();
    let pool = class_of.len();
    let never = plan.repeats == Repeats::Never;
    let mut free: Vec<usize> = (0..pool).collect();
    let mut out = Vec::with_capacity(plan.length);
    let take = |from: &[usize], free: &mut Vec<usize>| -> Result<usize, String> {
        let i = random::below(from.len())?;
        let v = *from.get(i).ok_or("nothing to choose from")?;
        if never {
            free.retain(|f| *f != v);
        }
        Ok(v)
    };
    for (ci, class) in plan.classes.iter().enumerate() {
        for _ in 0..class.min {
            let options: Vec<usize> = free
                .iter()
                .copied()
                .filter(|i| class_of.get(*i) == Some(&ci))
                .collect();
            out.push(take(&options, &mut free)?);
        }
    }
    while out.len() < plan.length {
        let options = free.clone();
        out.push(take(&options, &mut free)?);
    }
    for _ in 0..REJECTIONS {
        random::shuffle(&mut out)?;
        if plan.repeats != Repeats::NoAdjacent || out.windows(2).all(|w| w.first() != w.get(1)) {
            return Ok(out);
        }
    }
    Err("These settings leave no password that follows every rule.".into())
}

pub fn generate(r: &Recipe) -> Result<Zeroizing<String>, String> {
    let plan = plan(r)?;
    let pool = plan.pool();
    let class_of = plan.class_of();
    let mut chosen = None;
    for _ in 0..REJECTIONS {
        let drawn = draw(pool.len(), plan.length, plan.repeats)?;
        if satisfied(&plan, &class_of, &drawn) {
            chosen = Some(drawn);
            break;
        }
    }
    let indices = match chosen {
        Some(c) => c,
        None => constructive(&plan)?,
    };
    Ok(Zeroizing::new(
        indices.iter().filter_map(|i| pool.get(*i)).collect(),
    ))
}

fn ln_factorials(n: usize) -> Vec<f64> {
    let mut f = Vec::with_capacity(n + 1);
    let mut acc = 0.0f64;
    f.push(acc);
    for i in 1..=n {
        acc += (i as f64).ln();
        f.push(acc);
    }
    f
}

fn lse(a: f64, b: f64) -> f64 {
    if a == NEG {
        return b;
    }
    if b == NEG {
        return a;
    }
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    hi + (lo - hi).exp().ln_1p()
}

fn convolve(dp: &[f64], terms: &[f64]) -> Vec<f64> {
    (0..dp.len())
        .map(|t| {
            terms
                .iter()
                .enumerate()
                .take(t + 1)
                .filter_map(|(c, w)| dp.get(t - c).map(|d| d + w))
                .filter(|v| v.is_finite())
                .fold(NEG, lse)
        })
        .collect()
}

pub fn entropy(r: &Recipe) -> Result<f64, String> {
    let plan = plan(r)?;
    let n = plan.length;
    let pool: usize = plan.classes.iter().map(|c| c.chars.len()).sum();
    let fact = ln_factorials(n.max(pool));
    let lf = |i: usize| fact.get(i).copied().unwrap_or(0.0);
    let never = plan.repeats == Repeats::Never;
    let mut dp = vec![NEG; n + 1];
    if let Some(first) = dp.first_mut() {
        *first = 0.0;
    }
    for class in &plan.classes {
        let s = class.chars.len();
        let terms: Vec<f64> = (0..=n)
            .map(|c| {
                if c < class.min || (never && c > s) {
                    NEG
                } else if never {
                    lf(s) - lf(c) - lf(s - c)
                } else {
                    c as f64 * (s as f64).ln() - lf(c)
                }
            })
            .collect();
        dp = convolve(&dp, &terms);
    }
    let mut nat = lf(n) + dp.get(n).copied().unwrap_or(NEG);
    if plan.repeats == Repeats::NoAdjacent && n > 1 {
        let p = pool as f64;
        nat += p.ln() + (n - 1) as f64 * (p - 1.0).ln() - n as f64 * p.ln();
    }
    if !nat.is_finite() {
        return Err("These settings leave no valid password.".into());
    }
    Ok((nat / std::f64::consts::LN_2).max(0.0))
}
