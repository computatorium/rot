use std::cmp::Ordering;

use astro_float::{BigFloat, Consts, Radix, RoundingMode};

pub type Num = BigFloat;
pub type R<T> = Result<T, String>;

const RM: RoundingMode = RoundingMode::ToEven;
const GUARD_DIGITS: usize = 12;
const WHOLE_DIGITS: i64 = 40;
const PLAIN_LOW: i64 = -5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notation {
    Auto,
    Scientific,
    Engineering,
}

pub struct Dec {
    pub neg: bool,
    pub digits: Vec<u8>,
    pub exp: i64,
}

pub struct Arith {
    bits: usize,
    cc: Consts,
}

fn bits_for(digits: usize) -> usize {
    ((digits + GUARD_DIGITS) as f64 * std::f64::consts::LOG2_10).ceil() as usize
}

fn finite(n: Num) -> R<Num> {
    if n.is_nan() {
        Err("the result is undefined".into())
    } else if n.is_inf() {
        Err("the result is too large".into())
    } else {
        Ok(n)
    }
}

impl Arith {
    pub fn new(digits: usize) -> R<Arith> {
        let cc = Consts::new().map_err(|e| format!("cannot start arithmetic: {e:?}"))?;
        Ok(Arith {
            bits: bits_for(digits),
            cc,
        })
    }

    pub fn int(&self, v: i128) -> Num {
        BigFloat::from_i128(v, self.bits)
    }

    pub fn zero(&self) -> Num {
        self.int(0)
    }

    pub fn one(&self) -> Num {
        self.int(1)
    }

    pub fn parse(&mut self, s: &str) -> R<Num> {
        let n = BigFloat::parse(s, Radix::Dec, self.bits, RM, &mut self.cc);
        finite(n)
    }

    pub fn ratio(&mut self, s: &str) -> R<Num> {
        match s.split_once('/') {
            Some((a, b)) => {
                let (a, b) = (self.parse(a)?, self.parse(b)?);
                self.div(&a, &b)
            }
            None => self.parse(s),
        }
    }

    pub fn add(&self, a: &Num, b: &Num) -> R<Num> {
        finite(a.add(b, self.bits, RM))
    }

    pub fn sub(&self, a: &Num, b: &Num) -> R<Num> {
        finite(a.sub(b, self.bits, RM))
    }

    pub fn mul(&self, a: &Num, b: &Num) -> R<Num> {
        finite(a.mul(b, self.bits, RM))
    }

    pub fn div(&self, a: &Num, b: &Num) -> R<Num> {
        if b.is_zero() {
            return Err("division by zero".into());
        }
        finite(a.div(b, self.bits, RM))
    }

    pub fn neg(&self, a: &Num) -> Num {
        a.neg()
    }

    pub fn pow(&mut self, a: &Num, b: &Num) -> R<Num> {
        if a.is_zero() && b.is_negative() {
            return Err("division by zero".into());
        }
        if a.is_negative() && !b.is_int() {
            return Err("the result is not a real number".into());
        }
        let r = a.pow(b, self.bits, RM, &mut self.cc);
        finite(r)
    }

    pub fn powi(&mut self, a: &Num, n: i64) -> R<Num> {
        let e = self.int(i128::from(n));
        self.pow(a, &e)
    }

    pub fn sqrt(&self, a: &Num) -> R<Num> {
        if a.is_negative() {
            return Err("the square root of a negative number is not real".into());
        }
        finite(a.sqrt(self.bits, RM))
    }

    pub fn cbrt(&self, a: &Num) -> R<Num> {
        finite(a.cbrt(self.bits, RM))
    }

    pub fn ln(&mut self, a: &Num) -> R<Num> {
        if !a.is_positive() {
            return Err("the logarithm needs a positive number".into());
        }
        finite(a.ln(self.bits, RM, &mut self.cc))
    }

    pub fn log10(&mut self, a: &Num) -> R<Num> {
        if !a.is_positive() {
            return Err("the logarithm needs a positive number".into());
        }
        finite(a.log10(self.bits, RM, &mut self.cc))
    }

    pub fn log2(&mut self, a: &Num) -> R<Num> {
        if !a.is_positive() {
            return Err("the logarithm needs a positive number".into());
        }
        finite(a.log2(self.bits, RM, &mut self.cc))
    }

    pub fn exp(&mut self, a: &Num) -> R<Num> {
        finite(a.exp(self.bits, RM, &mut self.cc))
    }

    pub fn trig(&mut self, name: &str, a: &Num) -> R<Num> {
        let (p, cc) = (self.bits, &mut self.cc);
        let r = match name {
            "sin" => a.sin(p, RM, cc),
            "cos" => a.cos(p, RM, cc),
            "tan" => a.tan(p, RM, cc),
            "asin" => a.asin(p, RM, cc),
            "acos" => a.acos(p, RM, cc),
            "atan" => a.atan(p, RM, cc),
            "sinh" => a.sinh(p, RM, cc),
            "cosh" => a.cosh(p, RM, cc),
            "tanh" => a.tanh(p, RM, cc),
            "asinh" => a.asinh(p, RM, cc),
            "acosh" => a.acosh(p, RM, cc),
            "atanh" => a.atanh(p, RM, cc),
            _ => return Err(format!("unknown function {name}")),
        };
        finite(r)
    }

    pub fn atan2(&mut self, y: &Num, x: &Num) -> R<Num> {
        let pi = self.pi();
        if x.is_zero() {
            if y.is_zero() {
                return Err("atan2(0, 0) is undefined".into());
            }
            let half = self.div(&pi, &self.int(2))?;
            return Ok(if y.is_negative() { half.neg() } else { half });
        }
        let q = self.div(y, x)?;
        let a = self.trig("atan", &q)?;
        if x.is_negative() {
            if y.is_negative() {
                self.sub(&a, &pi)
            } else {
                self.add(&a, &pi)
            }
        } else {
            Ok(a)
        }
    }

    pub fn pi(&mut self) -> Num {
        self.cc.pi(self.bits, RM)
    }

    pub fn e(&mut self) -> Num {
        self.cc.e(self.bits, RM)
    }

    pub fn abs(&self, a: &Num) -> Num {
        a.abs()
    }

    pub fn floor(&self, a: &Num) -> Num {
        a.floor()
    }

    pub fn ceil(&self, a: &Num) -> Num {
        a.ceil()
    }

    pub fn trunc(&self, a: &Num) -> Num {
        a.int()
    }

    pub fn frac(&self, a: &Num) -> Num {
        a.fract()
    }

    pub fn round(&self, a: &Num) -> R<Num> {
        let half = self.div(&self.one(), &self.int(2))?;
        if a.is_negative() {
            Ok(self.sub(a, &half)?.int())
        } else {
            Ok(self.add(a, &half)?.int())
        }
    }

    pub fn cmp(&self, a: &Num, b: &Num) -> Ordering {
        a.cmp(b).map_or(Ordering::Equal, |c| c.cmp(&0))
    }

    pub fn is_zero(&self, a: &Num) -> bool {
        a.is_zero()
    }

    pub fn is_negative(&self, a: &Num) -> bool {
        a.is_negative()
    }

    pub fn dec(&mut self, a: &Num) -> Option<Dec> {
        let s = a.format(Radix::Dec, RM, &mut self.cc).ok()?;
        let (neg, s) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s.as_str()),
        };
        let (mant, exp) = match s.split_once('e') {
            Some((m, e)) => (m, e.parse::<i64>().ok()?),
            None => (s, 0),
        };
        let digits: Vec<u8> = mant
            .bytes()
            .filter(u8::is_ascii_digit)
            .map(|b| b - b'0')
            .collect();
        if digits.is_empty() {
            return None;
        }
        Some(Dec { neg, digits, exp })
    }

    pub fn as_i128(&mut self, a: &Num) -> Option<i128> {
        if !a.is_int() {
            return None;
        }
        let d = self.dec(a)?;
        if d.digits.iter().all(|x| *x == 0) {
            return Some(0);
        }
        let mut v: i128 = 0;
        for i in 0..=d.exp.max(0) {
            let digit = usize::try_from(i)
                .ok()
                .and_then(|i| d.digits.get(i))
                .copied()
                .unwrap_or(0);
            v = v.checked_mul(10)?.checked_add(i128::from(digit))?;
        }
        Some(if d.neg { -v } else { v })
    }

    pub fn format(&mut self, a: &Num, digits: usize, notation: Notation) -> String {
        let Some(d) = self.dec(a) else {
            return "undefined".into();
        };
        let whole = a.is_int() && d.exp >= 0 && d.exp < WHOLE_DIGITS;
        layout(d, digits, notation, whole)
    }
}

fn round_digits(mut digits: Vec<u8>, keep: usize, exp: &mut i64) -> Vec<u8> {
    if digits.len() > keep {
        let up = digits.get(keep).is_some_and(|d| *d >= 5);
        digits.truncate(keep);
        if up {
            let mut i = digits.len();
            loop {
                if i == 0 {
                    digits.insert(0, 1);
                    digits.truncate(keep.max(1));
                    *exp += 1;
                    break;
                }
                i -= 1;
                match digits.get_mut(i) {
                    Some(d) if *d == 9 => *d = 0,
                    Some(d) => {
                        *d += 1;
                        break;
                    }
                    None => break,
                }
            }
        }
    }
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    digits
}

fn text(digits: &[u8]) -> String {
    digits.iter().map(|d| char::from(b'0' + d)).collect()
}

fn layout(d: Dec, shown: usize, notation: Notation, whole: bool) -> String {
    let mut exp = d.exp;
    let keep = if whole {
        d.digits.len().max(1)
    } else {
        shown.max(1)
    };
    let digits = round_digits(d.digits, keep, &mut exp);
    let sign = if d.neg && digits.iter().any(|x| *x != 0) {
        "-"
    } else {
        ""
    };
    if digits.iter().all(|x| *x == 0) {
        return "0".into();
    }
    let len = digits.len() as i64;
    let plain = match notation {
        Notation::Auto => exp >= PLAIN_LOW && (exp < shown as i64 || whole),
        _ => false,
    };
    if plain {
        let body = if exp < 0 {
            format!("0.{}{}", "0".repeat((-exp - 1) as usize), text(&digits))
        } else if len > exp + 1 {
            let (i, f) = digits.split_at((exp + 1) as usize);
            format!("{}.{}", text(i), text(f))
        } else {
            format!("{}{}", text(&digits), "0".repeat((exp + 1 - len) as usize))
        };
        return format!("{sign}{body}");
    }
    let lead = if notation == Notation::Engineering {
        exp.rem_euclid(3) + 1
    } else {
        1
    };
    let e = exp - (lead - 1);
    let mut head = String::new();
    let mut tail = String::new();
    for (i, d) in digits.iter().enumerate() {
        let c = char::from(b'0' + d);
        if (i as i64) < lead {
            head.push(c);
        } else {
            tail.push(c);
        }
    }
    while (head.len() as i64) < lead {
        head.push('0');
    }
    let frac = if tail.is_empty() {
        String::new()
    } else {
        format!(".{tail}")
    };
    format!("{sign}{head}{frac}e{e}")
}

pub fn wrap(v: i128, bits: u32, signed: bool) -> i128 {
    let mask: u128 = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    let u = (v as u128) & mask;
    if signed && bits < 128 && (u >> (bits - 1)) & 1 == 1 {
        (u as i128) - (1i128 << bits)
    } else {
        u as i128
    }
}

pub fn in_base(v: i128, radix: u32, bits: u32) -> String {
    let mask: u128 = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    let u = (v as u128) & mask;
    match radix {
        16 => format!("0x{u:X}"),
        8 => format!("0o{u:o}"),
        2 => format!("0b{u:b}"),
        _ => v.to_string(),
    }
}
