use crate::num::{Arith, Num, R};
use crate::rates::Rates;

pub const DIMS: usize = 9;
pub type Dim = [i8; DIMS];

const SYMBOLS: [&str; DIMS] = ["m", "kg", "s", "A", "K", "mol", "cd", "cur", "bit"];
const DIM_KEYS: [&str; DIMS] = ["L", "M", "T", "I", "H", "N", "J", "C", "B"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prefixes {
    No,
    Si,
    Binary,
}

struct Def {
    names: &'static [&'static str],
    dim: &'static str,
    factor: &'static str,
    offset: &'static str,
    prefixes: Prefixes,
}

const fn u(
    names: &'static [&'static str],
    dim: &'static str,
    factor: &'static str,
    prefixes: Prefixes,
) -> Def {
    Def {
        names,
        dim,
        factor,
        offset: "",
        prefixes,
    }
}

const fn shifted(
    names: &'static [&'static str],
    dim: &'static str,
    factor: &'static str,
    offset: &'static str,
) -> Def {
    Def {
        names,
        dim,
        factor,
        offset,
        prefixes: Prefixes::No,
    }
}

use Prefixes::{Binary, No, Si};

const TABLE: &[Def] = &[
    u(&["m", "meter", "meters", "metre", "metres"], "L", "1", Si),
    u(&["in", "inch", "inches"], "L", "0.0254", No),
    u(&["ft", "foot", "feet"], "L", "0.3048", No),
    u(&["yd", "yard", "yards"], "L", "0.9144", No),
    u(&["mi", "mile", "miles"], "L", "1609.344", No),
    u(&["nmi"], "L", "1852", No),
    u(&["au"], "L", "149597870700", No),
    u(&["ly"], "L", "9460730472580800", No),
    u(&["pc", "parsec"], "L", "30856775814913673", Si),
    u(&["angstrom", "Å"], "L", "1e-10", No),
    u(&["g", "gram", "grams"], "M", "0.001", Si),
    u(&["t", "tonne", "tonnes"], "M", "1000", No),
    u(&["lb", "lbs", "pound", "pounds"], "M", "0.45359237", No),
    u(&["oz", "ounce", "ounces"], "M", "0.028349523125", No),
    u(&["st", "stone"], "M", "6.35029318", No),
    u(&["ct", "carat"], "M", "0.0002", No),
    u(&["ton", "tons"], "M", "907.18474", No),
    u(&["s", "sec", "second", "seconds"], "T", "1", Si),
    u(&["min", "minute", "minutes"], "T", "60", No),
    u(&["h", "hr", "hour", "hours"], "T", "3600", No),
    u(&["d", "day", "days"], "T", "86400", No),
    u(&["wk", "week", "weeks"], "T", "604800", No),
    u(&["month", "months"], "T", "2629746", No),
    u(&["yr", "year", "years"], "T", "31556952", No),
    u(&["A", "amp", "ampere", "amperes"], "I", "1", Si),
    u(&["K", "kelvin"], "H", "1", Si),
    shifted(&["°C", "degC", "celsius"], "H", "1", "273.15"),
    shifted(&["°F", "degF", "fahrenheit"], "H", "5/9", "459.67"),
    u(&["mol", "mole", "moles"], "N", "1", Si),
    u(&["cd", "candela"], "J", "1", Si),
    u(&["Hz", "hertz"], "T-1", "1", Si),
    u(&["rpm"], "T-1", "1/60", No),
    u(&["N", "newton", "newtons"], "L1 M1 T-2", "1", Si),
    u(&["lbf"], "L1 M1 T-2", "4.4482216152605", No),
    u(&["kgf"], "L1 M1 T-2", "9.80665", No),
    u(&["Pa", "pascal"], "L-1 M1 T-2", "1", Si),
    u(&["bar"], "L-1 M1 T-2", "100000", Si),
    u(&["atm"], "L-1 M1 T-2", "101325", No),
    u(&["psi"], "L-1 M1 T-2", "6894.757293168", No),
    u(&["mmHg"], "L-1 M1 T-2", "133.322387415", No),
    u(&["torr"], "L-1 M1 T-2", "101325/760", No),
    u(&["J", "joule", "joules"], "L2 M1 T-2", "1", Si),
    u(&["cal", "calorie", "calories"], "L2 M1 T-2", "4.184", Si),
    u(&["Wh"], "L2 M1 T-2", "3600", Si),
    u(&["eV"], "L2 M1 T-2", "1.602176634e-19", Si),
    u(&["BTU", "btu"], "L2 M1 T-2", "1055.05585262", No),
    u(&["erg"], "L2 M1 T-2", "1e-7", No),
    u(&["W", "watt", "watts"], "L2 M1 T-3", "1", Si),
    u(&["hp"], "L2 M1 T-3", "745.69987158227022", No),
    u(&["C", "coulomb"], "T1 I1", "1", Si),
    u(&["V", "volt", "volts"], "L2 M1 T-3 I-1", "1", Si),
    u(&["F", "farad"], "L-2 M-1 T4 I2", "1", Si),
    u(&["ohm", "Ω", "Ohm"], "L2 M1 T-3 I-2", "1", Si),
    u(&["S", "siemens"], "L-2 M-1 T3 I2", "1", Si),
    u(&["Wb", "weber"], "L2 M1 T-2 I-1", "1", Si),
    u(&["tesla"], "M1 T-2 I-1", "1", Si),
    u(&["H", "henry"], "L2 M1 T-2 I-2", "1", Si),
    u(&["ha", "hectare"], "L2", "10000", No),
    u(&["acre", "acres"], "L2", "4046.8564224", No),
    u(
        &["l", "L", "liter", "liters", "litre", "litres"],
        "L3",
        "0.001",
        Si,
    ),
    u(&["gal", "gallon", "gallons"], "L3", "0.003785411784", No),
    u(&["qt", "quart", "quarts"], "L3", "0.000946352946", No),
    u(&["pt", "pint", "pints"], "L3", "0.000473176473", No),
    u(&["cup", "cups"], "L3", "0.0002365882365", No),
    u(&["floz"], "L3", "0.0000295735295625", No),
    u(&["tbsp"], "L3", "0.00001478676478125", No),
    u(&["tsp"], "L3", "0.00000492892159375", No),
    u(&["kph"], "L1 T-1", "1/3.6", No),
    u(&["mph"], "L1 T-1", "0.44704", No),
    u(&["kn", "knot", "knots"], "L1 T-1", "1852/3600", No),
    u(&["mach"], "L1 T-1", "340.29", No),
    u(&["rad", "radian", "radians"], "", "1", Si),
    u(
        &["deg", "°", "degree", "degrees"],
        "",
        "0.017453292519943295769236907684886127134428718885417",
        No,
    ),
    u(
        &["grad", "gon"],
        "",
        "0.015707963267948966192313216916397514420985846996876",
        No,
    ),
    u(
        &["turn", "turns"],
        "",
        "6.2831853071795864769252867665590057683943387987502",
        No,
    ),
    u(&["bit", "bits"], "B", "1", Binary),
    u(&["B", "byte", "bytes"], "B", "8", Binary),
];

const ANGLES: &[&str] = &["rad", "deg", "grad", "turn"];

const PREFIXES: &[(&str, &str)] = &[
    ("", "1"),
    ("da", "1e1"),
    ("Yi", "1208925819614629174706176"),
    ("Zi", "1180591620717411303424"),
    ("Ei", "1152921504606846976"),
    ("Pi", "1125899906842624"),
    ("Ti", "1099511627776"),
    ("Gi", "1073741824"),
    ("Mi", "1048576"),
    ("Ki", "1024"),
    ("ki", "1024"),
    ("Y", "1e24"),
    ("Z", "1e21"),
    ("E", "1e18"),
    ("P", "1e15"),
    ("T", "1e12"),
    ("G", "1e9"),
    ("M", "1e6"),
    ("k", "1e3"),
    ("h", "1e2"),
    ("d", "1e-1"),
    ("c", "1e-2"),
    ("m", "1e-3"),
    ("µ", "1e-6"),
    ("u", "1e-6"),
    ("n", "1e-9"),
    ("p", "1e-12"),
    ("f", "1e-15"),
    ("a", "1e-18"),
    ("z", "1e-21"),
    ("y", "1e-24"),
];

const BINARY_FROM: usize = 2;
const BINARY_TO: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Atom {
    pub unit: usize,
    pub prefix: usize,
}

#[derive(Clone)]
pub struct Quantity {
    pub v: Num,
    pub dim: Dim,
    pub disp: Vec<(Atom, i8)>,
}

struct Unit {
    names: Vec<String>,
    dim: Dim,
    factor: Num,
    offset: Option<Num>,
    prefixes: Prefixes,
    angle: bool,
}

pub struct UnitRow {
    pub name: String,
    pub aliases: String,
    pub dimension: String,
    pub prefixes: &'static str,
}

pub struct Units {
    list: Vec<Unit>,
    prefix: Vec<Num>,
}

fn parse_dim(spec: &str) -> Dim {
    let mut d = [0i8; DIMS];
    for tok in spec.split_whitespace() {
        let key = tok.trim_end_matches(|c: char| c == '-' || c.is_ascii_digit());
        let exp = tok
            .get(key.len()..)
            .and_then(|e| e.parse::<i8>().ok())
            .unwrap_or(1);
        if let Some(i) = DIM_KEYS.iter().position(|k| *k == key)
            && let Some(slot) = d.get_mut(i)
        {
            *slot = exp;
        }
    }
    d
}

impl Units {
    pub fn new(ar: &mut Arith, rates: Option<&Rates>) -> R<Units> {
        let mut list = Vec::new();
        for def in TABLE {
            let offset = if def.offset.is_empty() {
                None
            } else {
                Some(ar.ratio(def.offset)?)
            };
            list.push(Unit {
                names: def.names.iter().map(|n| (*n).to_string()).collect(),
                dim: parse_dim(def.dim),
                factor: ar.ratio(def.factor)?,
                offset,
                prefixes: def.prefixes,
                angle: def.names.iter().any(|n| ANGLES.contains(n)),
            });
        }
        if let Some(r) = rates {
            let mut cur = [0i8; DIMS];
            if let Some(slot) = cur.get_mut(7) {
                *slot = 1;
            }
            for (code, symbol, per_eur) in r.entries() {
                let rate = ar.parse(per_eur)?;
                let mut names = vec![code.to_string()];
                names.extend(symbol.map(str::to_string));
                list.push(Unit {
                    names,
                    dim: cur,
                    factor: ar.div(&ar.one(), &rate)?,
                    offset: None,
                    prefixes: Prefixes::No,
                    angle: false,
                });
            }
        }
        let mut prefix = Vec::new();
        for (_, f) in PREFIXES {
            prefix.push(ar.parse(f)?);
        }
        Ok(Units { list, prefix })
    }

    pub fn rows(&self) -> Vec<UnitRow> {
        self.list
            .iter()
            .map(|u| UnitRow {
                name: u.names.first().cloned().unwrap_or_default(),
                aliases: u
                    .names
                    .iter()
                    .skip(1)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                dimension: dim_label(&u.dim),
                prefixes: match u.prefixes {
                    Prefixes::No => "",
                    Prefixes::Si => "SI",
                    Prefixes::Binary => "SI, binary",
                },
            })
            .collect()
    }

    pub fn names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for u in &self.list {
            out.extend(u.names.iter().cloned());
        }
        out
    }

    pub fn find(&self, name: &str) -> Option<Atom> {
        if let Some(i) = self
            .list
            .iter()
            .position(|u| u.names.iter().any(|n| n == name))
        {
            return Some(Atom { unit: i, prefix: 0 });
        }
        for (pi, (sym, _)) in PREFIXES.iter().enumerate().skip(1) {
            let Some(rest) = name.strip_prefix(sym) else {
                continue;
            };
            let binary = (BINARY_FROM..=BINARY_TO).contains(&pi);
            let found = self.list.iter().position(|u| {
                u.names.iter().any(|n| n == rest)
                    && match u.prefixes {
                        Prefixes::No => false,
                        Prefixes::Si => !binary,
                        Prefixes::Binary => true,
                    }
            });
            if let Some(i) = found {
                return Some(Atom {
                    unit: i,
                    prefix: pi,
                });
            }
        }
        None
    }

    pub fn atom_name(&self, a: Atom) -> String {
        let base = self
            .list
            .get(a.unit)
            .and_then(|u| u.names.first())
            .map_or("?", String::as_str);
        let sym = PREFIXES.get(a.prefix).map_or("", |p| p.0);
        format!("{sym}{base}")
    }

    pub fn is_angle(&self, a: Atom) -> bool {
        self.list.get(a.unit).is_some_and(|u| u.angle)
    }

    pub fn has_offset(&self, a: Atom) -> bool {
        self.list.get(a.unit).is_some_and(|u| u.offset.is_some())
    }

    fn unit(&self, a: Atom) -> R<&Unit> {
        self.list.get(a.unit).ok_or_else(|| "unknown unit".into())
    }

    fn factor(&self, ar: &mut Arith, a: Atom) -> R<Num> {
        let u = self.unit(a)?;
        match self.prefix.get(a.prefix) {
            Some(p) => ar.mul(p, &u.factor),
            None => Ok(u.factor.clone()),
        }
    }

    pub fn atom(&self, ar: &mut Arith, a: Atom) -> R<Quantity> {
        let u = self.unit(a)?;
        Ok(Quantity {
            v: self.factor(ar, a)?,
            dim: u.dim,
            disp: vec![(a, 1)],
        })
    }

    pub fn offset_value(&self, ar: &mut Arith, a: Atom, n: &Num) -> R<Quantity> {
        let u = self.unit(a)?;
        let off = u.offset.clone().unwrap_or_else(|| ar.zero());
        let shifted = ar.add(n, &off)?;
        let f = self.factor(ar, a)?;
        Ok(Quantity {
            v: ar.mul(&shifted, &f)?,
            dim: u.dim,
            disp: vec![(a, 1)],
        })
    }

    pub fn scale(&self, ar: &mut Arith, disp: &[(Atom, i8)]) -> R<Num> {
        let mut f = ar.one();
        for (a, e) in disp {
            let af = self.factor(ar, *a)?;
            let p = ar.powi(&af, i64::from(*e))?;
            f = ar.mul(&f, &p)?;
        }
        Ok(f)
    }

    pub fn shown_value(&self, ar: &mut Arith, q: &Quantity) -> R<Num> {
        if q.disp.is_empty() {
            return Ok(q.v.clone());
        }
        if let [(a, 1)] = q.disp.as_slice()
            && let Some(off) = self.unit(*a)?.offset.clone()
        {
            let f = self.factor(ar, *a)?;
            let x = ar.div(&q.v, &f)?;
            return ar.sub(&x, &off);
        }
        let f = self.scale(ar, &q.disp)?;
        ar.div(&q.v, &f)
    }

    pub fn label(&self, disp: &[(Atom, i8)]) -> String {
        let mut top: Vec<String> = Vec::new();
        let mut bottom = String::new();
        for (a, e) in disp {
            let n = self.atom_name(*a);
            let mag = e.unsigned_abs();
            let item = if mag == 1 { n } else { format!("{n}^{mag}") };
            if *e > 0 {
                top.push(item);
            } else {
                bottom.push('/');
                bottom.push_str(&item);
            }
        }
        if top.is_empty() && !bottom.is_empty() {
            top.push("1".into());
        }
        format!("{}{bottom}", top.join(" "))
    }
}

pub fn dim_label(d: &Dim) -> String {
    let mut top = Vec::new();
    let mut bottom = Vec::new();
    for (i, e) in d.iter().enumerate() {
        let sym = SYMBOLS.get(i).copied().unwrap_or("?");
        let item = if e.unsigned_abs() == 1 {
            sym.to_string()
        } else {
            format!("{sym}^{}", e.unsigned_abs())
        };
        if *e > 0 {
            top.push(item);
        } else if *e < 0 {
            bottom.push(item);
        }
    }
    if top.is_empty() {
        top.push("1".into());
    }
    let mut s = top.join(" ");
    for b in bottom {
        s.push('/');
        s.push_str(&b);
    }
    s
}

pub fn merge(a: &[(Atom, i8)], b: &[(Atom, i8)], sign: i8) -> Vec<(Atom, i8)> {
    let mut out: Vec<(Atom, i8)> = a.to_vec();
    for (atom, e) in b {
        let e = e.saturating_mul(sign);
        match out.iter_mut().find(|(x, _)| x == atom) {
            Some(slot) => slot.1 = slot.1.saturating_add(e),
            None => out.push((*atom, e)),
        }
    }
    out.retain(|(_, e)| *e != 0);
    out
}

pub fn dim_add(a: &Dim, b: &Dim, sign: i8) -> Dim {
    let mut out = *a;
    for (x, y) in out.iter_mut().zip(b) {
        *x = x.saturating_add(y.saturating_mul(sign));
    }
    out
}

pub fn dim_scale(a: &Dim, n: i8) -> Dim {
    let mut out = *a;
    for x in &mut out {
        *x = x.saturating_mul(n);
    }
    out
}

pub fn dimensionless(d: &Dim) -> bool {
    d.iter().all(|e| *e == 0)
}
