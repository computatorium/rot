use std::collections::HashMap;

use crate::num::{Arith, Notation, Num, R, in_base, wrap};
use crate::rates::Rates;
use crate::syntax::{self, Node, Stmt};
use crate::units::{Quantity, Units, dim_add, dim_label, dim_scale, dimensionless, merge};

const MAX_STEPS: u32 = 400_000;
const MAX_DEPTH: usize = 120;
const MAX_FACTORIAL: i128 = 20_000;
const MAX_UNIT_POWER: i128 = 100;

const CONSTANTS: &[(&[&str], &str)] = &[
    (&["c"], "299792458 m/s"),
    (&["g0"], "9.80665 m/s^2"),
    (&["NA"], "6.02214076e23 / mol"),
    (&["kboltz"], "1.380649e-23 J/K"),
    (&["R"], "8.314462618 J/(mol K)"),
    (&["planck"], "6.62607015e-34 J s"),
    (&["qe"], "1.602176634e-19 C"),
    (&["G"], "6.6743e-11 m^3/(kg s^2)"),
    (&["eps0"], "8.8541878128e-12 F/m"),
    (&["mu0"], "1.25663706212e-6 N/A^2"),
];

pub const FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "asinh", "acosh",
    "atanh", "sqrt", "cbrt", "root", "ln", "log", "log2", "log10", "logb", "exp", "abs", "sign",
    "floor", "ceil", "round", "trunc", "frac", "min", "max", "sum", "avg", "mean", "prod", "gcd",
    "lcm", "fact", "ncr", "npr", "hypot", "deg", "rad", "mod", "if", "rol", "ror", "popcount",
    "pmt", "pv", "fv", "nper", "rate", "npv", "irr", "sln", "syd", "ddb", "effect", "nominal",
];

const NAMES: &[&str] = &["pi", "π", "e", "tau", "τ", "phi", "φ"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Angle {
    Degrees,
    Radians,
    Gradians,
}

#[derive(Clone, Copy, Debug)]
pub struct Opts {
    pub angle: Angle,
    pub bits: u32,
    pub signed: bool,
    pub digits: usize,
    pub notation: Notation,
    pub base: u32,
    pub programmer: bool,
}

pub struct Answer {
    pub q: Quantity,
    pub base: Option<u32>,
}

pub enum Outcome {
    Empty,
    Value(Answer),
    Defined(String),
    Error(String),
}

struct UserFn {
    params: Vec<String>,
    body: Node,
}

pub struct Engine {
    pub(crate) ar: Arith,
    pub(crate) units: Units,
    pub opts: Opts,
    pub digits: usize,
    vars: HashMap<String, Quantity>,
    funcs: HashMap<String, UserFn>,
    consts: HashMap<String, Quantity>,
    locals: Vec<HashMap<String, Quantity>>,
    ans: Option<Quantity>,
    steps: u32,
}

fn base_word(n: &Node) -> Option<u32> {
    match n {
        Node::Var(w) => match w.as_str() {
            "hex" => Some(16),
            "dec" => Some(10),
            "oct" => Some(8),
            "bin" => Some(2),
            _ => None,
        },
        _ => None,
    }
}

fn outer_base(n: &Node) -> Option<u32> {
    match n {
        Node::Convert(_, t) => base_word(t),
        _ => None,
    }
}

impl Engine {
    pub fn new(opts: Opts, precision: usize, rates: Option<&Rates>) -> R<Engine> {
        let mut ar = Arith::new(precision)?;
        let units = Units::new(&mut ar, rates)?;
        let mut e = Engine {
            ar,
            units,
            opts,
            digits: opts.digits,
            vars: HashMap::new(),
            funcs: HashMap::new(),
            consts: HashMap::new(),
            locals: Vec::new(),
            ans: None,
            steps: 0,
        };
        e.build_constants()?;
        Ok(e)
    }

    fn build_constants(&mut self) -> R<()> {
        for (names, text) in CONSTANTS {
            let q = self.eval_text(text)?;
            for n in *names {
                self.consts.insert((*n).to_string(), q.clone());
            }
        }
        Ok(())
    }

    fn eval_text(&mut self, text: &str) -> R<Quantity> {
        match self.parse(text)? {
            Some(Stmt::Expr(n)) => self.eval(&n),
            _ => Err("bad constant".into()),
        }
    }

    pub fn reset(&mut self) {
        self.vars.clear();
        self.funcs.clear();
        self.locals.clear();
        self.ans = None;
    }

    pub fn is_function(&self, name: &str) -> bool {
        FUNCTIONS.contains(&name) || self.funcs.contains_key(name)
    }

    fn parse(&self, text: &str) -> R<Option<Stmt>> {
        syntax::parse(text, &|n| self.is_function(n))
    }

    pub fn unit_rows(&self) -> Vec<crate::units::UnitRow> {
        self.units.rows()
    }

    pub fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = FUNCTIONS.iter().map(|s| (*s).to_string()).collect();
        out.extend(NAMES.iter().map(|s| (*s).to_string()));
        out.extend(self.consts.keys().cloned());
        out.extend(self.vars.keys().cloned());
        out.extend(self.funcs.keys().cloned());
        out.extend(["ans", "hex", "bin", "oct", "dec", "to"].map(String::from));
        out.extend(self.units.names());
        out
    }

    pub fn run(&mut self, line: &str) -> Outcome {
        self.steps = 0;
        self.locals.clear();
        let stmt = match self.parse(line) {
            Ok(Some(s)) => s,
            Ok(None) => return Outcome::Empty,
            Err(e) => return Outcome::Error(e),
        };
        match self.statement(stmt) {
            Ok(o) => o,
            Err(e) => Outcome::Error(e),
        }
    }

    fn statement(&mut self, stmt: Stmt) -> R<Outcome> {
        match stmt {
            Stmt::Expr(n) => {
                let q = self.eval(&n)?;
                self.ans = Some(q.clone());
                Ok(Outcome::Value(Answer {
                    q,
                    base: outer_base(&n),
                }))
            }
            Stmt::Assign(name, n) => {
                self.check_name(&name)?;
                let q = self.eval(&n)?;
                self.vars.insert(name, q.clone());
                self.ans = Some(q.clone());
                Ok(Outcome::Value(Answer {
                    q,
                    base: outer_base(&n),
                }))
            }
            Stmt::Define(name, params, body) => {
                self.check_name(&name)?;
                if FUNCTIONS.contains(&name.as_str()) {
                    return Err(format!("{name} is a built-in function"));
                }
                let label = format!("{name}({})", params.join(", "));
                self.funcs.insert(name, UserFn { params, body });
                Ok(Outcome::Defined(label))
            }
        }
    }

    fn check_name(&self, name: &str) -> R<()> {
        if name == "ans" || NAMES.contains(&name) || FUNCTIONS.contains(&name) {
            return Err(format!("{name} cannot be redefined"));
        }
        Ok(())
    }

    fn scalar(&self, v: Num) -> Quantity {
        Quantity {
            v,
            dim: [0; crate::units::DIMS],
            disp: Vec::new(),
        }
    }

    fn plain(&self, q: &Quantity) -> R<Num> {
        if dimensionless(&q.dim) {
            Ok(q.v.clone())
        } else {
            Err(format!(
                "expected a plain number, not {}",
                dim_label(&q.dim)
            ))
        }
    }

    fn whole(&mut self, q: &Quantity) -> R<i128> {
        let v = self.plain(q)?;
        self.ar
            .as_i128(&v)
            .ok_or_else(|| "expected a whole number".to_string())
    }

    fn int_q(&self, v: i128) -> Quantity {
        self.scalar(self.ar.int(v))
    }

    fn tidy(&self, mut q: Quantity) -> Quantity {
        if dimensionless(&q.dim) && !q.disp.iter().any(|(a, _)| self.units.is_angle(*a)) {
            q.disp.clear();
        }
        q
    }

    fn add_q(&self, a: &Quantity, b: &Quantity, sub: bool) -> R<Quantity> {
        if a.dim != b.dim {
            return Err(format!(
                "cannot {} {} and {}",
                if sub { "subtract" } else { "add" },
                dim_label(&a.dim),
                dim_label(&b.dim)
            ));
        }
        let v = if sub {
            self.ar.sub(&a.v, &b.v)?
        } else {
            self.ar.add(&a.v, &b.v)?
        };
        let disp = if a.disp.is_empty() {
            b.disp.clone()
        } else {
            a.disp.clone()
        };
        Ok(Quantity {
            v,
            dim: a.dim,
            disp,
        })
    }

    fn mul_q(&self, a: &Quantity, b: &Quantity) -> R<Quantity> {
        Ok(self.tidy(Quantity {
            v: self.ar.mul(&a.v, &b.v)?,
            dim: dim_add(&a.dim, &b.dim, 1),
            disp: merge(&a.disp, &b.disp, 1),
        }))
    }

    fn div_q(&self, a: &Quantity, b: &Quantity) -> R<Quantity> {
        Ok(self.tidy(Quantity {
            v: self.ar.div(&a.v, &b.v)?,
            dim: dim_add(&a.dim, &b.dim, -1),
            disp: merge(&a.disp, &b.disp, -1),
        }))
    }

    fn pow_q(&mut self, a: &Quantity, b: &Quantity) -> R<Quantity> {
        let e = self.plain(b)?;
        if dimensionless(&a.dim) {
            let v = self.ar.pow(&a.v, &e)?;
            return Ok(self.scalar(v));
        }
        let n = self
            .ar
            .as_i128(&e)
            .filter(|n| n.abs() <= MAX_UNIT_POWER)
            .ok_or_else(|| "units can only be raised to whole powers".to_string())?;
        let n8 = i8::try_from(n).map_err(|_| "the power is too large".to_string())?;
        let v = self.ar.pow(&a.v, &e)?;
        let disp = a
            .disp
            .iter()
            .map(|(x, k)| (*x, k.saturating_mul(n8)))
            .collect();
        Ok(Quantity {
            v,
            dim: dim_scale(&a.dim, n8),
            disp,
        })
    }

    fn root_q(&mut self, a: &Quantity, n: i8) -> R<Quantity> {
        let disp_ok = a.disp.iter().all(|(_, k)| k % n == 0);
        let dim_ok = a.dim.iter().all(|k| k % n == 0);
        if !disp_ok || !dim_ok {
            return Err("the units cannot be rooted".into());
        }
        let v = match n {
            2 => self.ar.sqrt(&a.v)?,
            3 => self.ar.cbrt(&a.v)?,
            _ => {
                let p = self.ar.div(&self.ar.one(), &self.ar.int(i128::from(n)))?;
                self.ar.pow(&a.v, &p)?
            }
        };
        Ok(Quantity {
            v,
            dim: a.dim.map(|k| k / n),
            disp: a.disp.iter().map(|(x, k)| (*x, k / n)).collect(),
        })
    }

    fn unit_atom(&self, name: &str) -> Option<crate::units::Atom> {
        if self.locals.last().is_some_and(|l| l.contains_key(name))
            || self.vars.contains_key(name)
            || self.consts.contains_key(name)
        {
            return None;
        }
        self.units.find(name)
    }

    fn lookup(&mut self, name: &str) -> R<Quantity> {
        if let Some(q) = self.locals.last().and_then(|l| l.get(name)) {
            return Ok(q.clone());
        }
        if let Some(q) = self.vars.get(name) {
            return Ok(q.clone());
        }
        match name {
            "ans" => {
                return self
                    .ans
                    .clone()
                    .ok_or_else(|| "there is no previous result".to_string());
            }
            "pi" | "π" => {
                let v = self.ar.pi();
                return Ok(self.scalar(v));
            }
            "e" => {
                let v = self.ar.e();
                return Ok(self.scalar(v));
            }
            "tau" | "τ" => {
                let pi = self.ar.pi();
                let v = self.ar.mul(&pi, &self.ar.int(2))?;
                return Ok(self.scalar(v));
            }
            "phi" | "φ" => {
                let five = self.ar.sqrt(&self.ar.int(5))?;
                let s = self.ar.add(&self.ar.one(), &five)?;
                let v = self.ar.div(&s, &self.ar.int(2))?;
                return Ok(self.scalar(v));
            }
            _ => {}
        }
        if let Some(q) = self.consts.get(name) {
            return Ok(q.clone());
        }
        if let Some(a) = self.units.find(name) {
            return self.units.atom(&mut self.ar, a);
        }
        if name.len() == 3 && name.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(format!(
                "{name} is not a known currency; update the exchange rates from the Tools menu"
            ));
        }
        Err(format!("unknown name '{name}'"))
    }

    fn times(&mut self, lhs: Quantity, rhs: &Node) -> R<Quantity> {
        if let Node::Var(name) = rhs
            && let Some(atom) = self.unit_atom(name)
            && self.units.has_offset(atom)
            && lhs.disp.is_empty()
            && dimensionless(&lhs.dim)
        {
            return self.units.offset_value(&mut self.ar, atom, &lhs.v);
        }
        let r = self.eval(rhs)?;
        self.mul_q(&lhs, &r)
    }

    pub fn eval(&mut self, n: &Node) -> R<Quantity> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err("the calculation is too long".into());
        }
        match n {
            Node::Num(s) => {
                let v = self.ar.parse(s)?;
                Ok(self.scalar(v))
            }
            Node::Int(v) => {
                let v = i128::try_from(*v).map_err(|_| "the number is too large".to_string())?;
                Ok(self.int_q(v))
            }
            Node::Var(name) => self.lookup(name),
            Node::Neg(a) => {
                let q = self.eval(a)?;
                Ok(Quantity {
                    v: self.ar.neg(&q.v),
                    ..q
                })
            }
            Node::BitNot(a) => {
                let q = self.eval(a)?;
                let x = self.whole(&q)?;
                Ok(self.int_q(wrap(!x, self.opts.bits, self.opts.signed)))
            }
            Node::Percent(a) => {
                let q = self.eval(a)?;
                let v = self.ar.div(&q.v, &self.ar.int(100))?;
                Ok(Quantity { v, ..q })
            }
            Node::Fact(a) => {
                let q = self.eval(a)?;
                let k = self.whole(&q)?;
                self.factorial(k)
            }
            Node::Implicit(a, b) => {
                let l = self.eval(a)?;
                self.times(l, b)
            }
            Node::Convert(a, t) => {
                let q = self.eval(a)?;
                if base_word(t).is_some() {
                    return Ok(q);
                }
                let target = self.eval(t)?;
                if target.disp.is_empty() {
                    return Err("expected a unit after '->'".into());
                }
                if target.dim != q.dim {
                    return Err(format!(
                        "cannot convert {} to {}",
                        dim_label(&q.dim),
                        dim_label(&target.dim)
                    ));
                }
                Ok(Quantity {
                    v: q.v,
                    dim: q.dim,
                    disp: target.disp,
                })
            }
            Node::Call(name, args) => self.call(name, args),
            Node::Bin(op, a, b) => self.binary(op, a, b),
        }
    }

    fn binary(&mut self, op: &str, a: &Node, b: &Node) -> R<Quantity> {
        let l = self.eval(a)?;
        match op {
            "+" | "-" => {
                let r = if let Node::Percent(p) = b {
                    let pq = self.eval(p)?;
                    let pv = self.plain(&pq)?;
                    let frac = self.ar.div(&pv, &self.ar.int(100))?;
                    Quantity {
                        v: self.ar.mul(&l.v, &frac)?,
                        dim: l.dim,
                        disp: l.disp.clone(),
                    }
                } else {
                    self.eval(b)?
                };
                self.add_q(&l, &r, op == "-")
            }
            "*" => self.times(l, b),
            "/" => {
                let r = self.eval(b)?;
                self.div_q(&l, &r)
            }
            "^" => {
                let r = self.eval(b)?;
                self.pow_q(&l, &r)
            }
            "mod" => {
                let r = self.eval(b)?;
                if l.dim != r.dim {
                    return Err("mod needs matching units".into());
                }
                let q = self.ar.div(&l.v, &r.v)?;
                let m = self.ar.mul(&r.v, &self.ar.floor(&q))?;
                Ok(Quantity {
                    v: self.ar.sub(&l.v, &m)?,
                    ..l
                })
            }
            "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                let r = self.eval(b)?;
                if l.dim != r.dim {
                    return Err("only like quantities can be compared".into());
                }
                let c = self.ar.cmp(&l.v, &r.v);
                let yes = match op {
                    "==" => c.is_eq(),
                    "!=" => c.is_ne(),
                    "<" => c.is_lt(),
                    ">" => c.is_gt(),
                    "<=" => c.is_le(),
                    _ => c.is_ge(),
                };
                Ok(self.int_q(i128::from(yes)))
            }
            _ => {
                let r = self.eval(b)?;
                let (x, y) = (self.whole(&l)?, self.whole(&r)?);
                let (bits, signed) = (self.opts.bits, self.opts.signed);
                let out = match op {
                    "&" => x & y,
                    "|" => x | y,
                    "xor" => x ^ y,
                    "<<" | ">>" => {
                        let n = u32::try_from(y).map_err(|_| "bad shift count".to_string())?;
                        if n >= 128 {
                            0
                        } else if op == "<<" {
                            ((x as u128) << n) as i128
                        } else {
                            wrap(x, bits, signed) >> n
                        }
                    }
                    _ => return Err(format!("unknown operator {op}")),
                };
                Ok(self.int_q(wrap(out, bits, signed)))
            }
        }
    }

    fn factorial(&mut self, k: i128) -> R<Quantity> {
        if !(0..=MAX_FACTORIAL).contains(&k) {
            return Err("the factorial needs a whole number from 0 to 20000".into());
        }
        let mut v = self.ar.one();
        for i in 2..=k {
            v = self.ar.mul(&v, &self.ar.int(i))?;
        }
        Ok(self.scalar(v))
    }

    fn call(&mut self, name: &str, args: &[Node]) -> R<Quantity> {
        if name == "if" {
            if args.len() != 3 {
                return Err("if needs a condition and two results".into());
            }
            let c = match args.first() {
                Some(n) => self.eval(n)?,
                None => return Err("if needs a condition".into()),
            };
            let pick = if self.ar.is_zero(&c.v) { 2 } else { 1 };
            return match args.get(pick) {
                Some(n) => self.eval(n),
                None => Err("if needs two results".into()),
            };
        }
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.eval(a)?);
        }
        if let Some(f) = self.funcs.get(name) {
            if f.params.len() != values.len() {
                return Err(format!(
                    "{name} takes {} arguments, not {}",
                    f.params.len(),
                    values.len()
                ));
            }
            if self.locals.len() >= MAX_DEPTH {
                return Err("the function calls itself too deeply".into());
            }
            let body = f.body.clone();
            let frame: HashMap<String, Quantity> = f.params.iter().cloned().zip(values).collect();
            self.locals.push(frame);
            let r = self.eval(&body);
            self.locals.pop();
            return r;
        }
        if FUNCTIONS.contains(&name) {
            return self.builtin(name, &values);
        }
        if let [one] = values.as_slice() {
            let base = self.lookup(name)?;
            return self.mul_q(&base, one);
        }
        Err(format!("unknown function '{name}'"))
    }

    pub fn angle_factor(&mut self) -> R<Num> {
        let pi = self.ar.pi();
        match self.opts.angle {
            Angle::Radians => Ok(self.ar.one()),
            Angle::Degrees => self.ar.div(&pi, &self.ar.int(180)),
            Angle::Gradians => self.ar.div(&pi, &self.ar.int(200)),
        }
    }

    pub(crate) fn radians(&mut self, q: &Quantity) -> R<Num> {
        if q.disp.iter().any(|(a, _)| self.units.is_angle(*a)) {
            return Ok(q.v.clone());
        }
        let v = self.plain(q)?;
        let f = self.angle_factor()?;
        self.ar.mul(&v, &f)
    }

    pub(crate) fn plain_arg(&self, a: &[Quantity], i: usize) -> R<Num> {
        match a.get(i) {
            Some(q) => self.plain(q),
            None => Err("missing argument".into()),
        }
    }

    pub(crate) fn arg<'a>(&self, a: &'a [Quantity], i: usize) -> R<&'a Quantity> {
        a.get(i).ok_or_else(|| "missing argument".to_string())
    }

    pub(crate) fn arity(&self, name: &str, a: &[Quantity], lo: usize, hi: usize) -> R<()> {
        if a.len() < lo || a.len() > hi {
            return Err(if lo == hi {
                format!("{name} takes {lo} arguments")
            } else {
                format!("{name} takes {lo} to {hi} arguments")
            });
        }
        Ok(())
    }

    pub(crate) fn shown_map(
        &mut self,
        q: &Quantity,
        f: impl FnOnce(&mut Arith, &Num) -> R<Num>,
    ) -> R<Quantity> {
        let shown = self.units.shown_value(&mut self.ar, q)?;
        let r = f(&mut self.ar, &shown)?;
        if let [(a, 1)] = q.disp.as_slice()
            && self.units.has_offset(*a)
        {
            return self.units.offset_value(&mut self.ar, *a, &r);
        }
        let scale = self.units.scale(&mut self.ar, &q.disp)?;
        Ok(Quantity {
            v: self.ar.mul(&r, &scale)?,
            dim: q.dim,
            disp: q.disp.clone(),
        })
    }

    fn builtin(&mut self, name: &str, a: &[Quantity]) -> R<Quantity> {
        match name {
            "sin" | "cos" | "tan" | "sinh" | "cosh" | "tanh" | "asinh" | "acosh" | "atanh" => {
                self.arity(name, a, 1, 1)?;
                let x = if matches!(name, "sin" | "cos" | "tan") {
                    self.radians(self.arg(a, 0)?)?
                } else {
                    self.plain_arg(a, 0)?
                };
                let v = self.ar.trig(name, &x)?;
                Ok(self.scalar(v))
            }
            "asin" | "acos" | "atan" => {
                self.arity(name, a, 1, 1)?;
                let x = self.plain_arg(a, 0)?;
                let r = self.ar.trig(name, &x)?;
                let f = self.angle_factor()?;
                let v = self.ar.div(&r, &f)?;
                Ok(self.scalar(v))
            }
            "atan2" => {
                self.arity(name, a, 2, 2)?;
                let (y, x) = (self.arg(a, 0)?, self.arg(a, 1)?);
                if y.dim != x.dim {
                    return Err("atan2 needs matching units".into());
                }
                let r = self.ar.atan2(&y.v, &x.v)?;
                let f = self.angle_factor()?;
                let v = self.ar.div(&r, &f)?;
                Ok(self.scalar(v))
            }
            "sqrt" => {
                self.arity(name, a, 1, 1)?;
                self.root_q(self.arg(a, 0)?, 2)
            }
            "cbrt" => {
                self.arity(name, a, 1, 1)?;
                self.root_q(self.arg(a, 0)?, 3)
            }
            "root" => {
                self.arity(name, a, 2, 2)?;
                let n = self.whole(self.arg(a, 1)?)?;
                let n = i8::try_from(n).ok().filter(|n| *n >= 1).ok_or_else(|| {
                    "the root index must be a small positive whole number".to_string()
                })?;
                self.root_q(self.arg(a, 0)?, n)
            }
            "ln" | "log" | "log10" | "log2" | "exp" => {
                self.arity(name, a, 1, 1)?;
                let x = self.plain_arg(a, 0)?;
                let v = match name {
                    "ln" => self.ar.ln(&x)?,
                    "log" | "log10" => self.ar.log10(&x)?,
                    "log2" => self.ar.log2(&x)?,
                    _ => self.ar.exp(&x)?,
                };
                Ok(self.scalar(v))
            }
            "logb" => {
                self.arity(name, a, 2, 2)?;
                let (x, b) = (self.plain_arg(a, 0)?, self.plain_arg(a, 1)?);
                let (lx, lb) = (self.ar.ln(&x)?, self.ar.ln(&b)?);
                let v = self.ar.div(&lx, &lb)?;
                Ok(self.scalar(v))
            }
            "abs" | "sign" | "floor" | "ceil" | "trunc" | "frac" => {
                self.arity(name, a, 1, 1)?;
                let q = self.arg(a, 0)?.clone();
                if name == "sign" {
                    let s = if self.ar.is_zero(&q.v) {
                        0
                    } else if self.ar.is_negative(&q.v) {
                        -1
                    } else {
                        1
                    };
                    return Ok(self.int_q(s));
                }
                self.shown_map(&q, |ar, x| {
                    Ok(match name {
                        "abs" => ar.abs(x),
                        "floor" => ar.floor(x),
                        "ceil" => ar.ceil(x),
                        "trunc" => ar.trunc(x),
                        _ => ar.frac(x),
                    })
                })
            }
            "round" => {
                self.arity(name, a, 1, 2)?;
                let q = self.arg(a, 0)?.clone();
                let places = if a.len() == 2 {
                    i64::try_from(self.whole(self.arg(a, 1)?)?)
                        .map_err(|_| "too many places".to_string())?
                } else {
                    0
                };
                self.shown_map(&q, |ar, x| {
                    let ten = ar.int(10);
                    let k = ar.powi(&ten, places)?;
                    let r = ar.round(&ar.mul(x, &k)?)?;
                    ar.div(&r, &k)
                })
            }
            "min" | "max" | "sum" | "avg" | "mean" | "prod" => self.aggregate(name, a),
            "gcd" | "lcm" => {
                self.arity(name, a, 2, usize::MAX)?;
                let too_large = || "the result is too large".to_string();
                let mut acc = self
                    .whole(self.arg(a, 0)?)?
                    .checked_abs()
                    .ok_or_else(too_large)?;
                for q in a.iter().skip(1) {
                    let y = self.whole(q)?.checked_abs().ok_or_else(too_large)?;
                    let g = gcd(acc, y);
                    acc = if name == "gcd" {
                        g
                    } else if g == 0 {
                        0
                    } else {
                        (acc / g)
                            .checked_mul(y)
                            .ok_or_else(|| "the result is too large".to_string())?
                    };
                }
                Ok(self.int_q(acc))
            }
            "fact" => {
                self.arity(name, a, 1, 1)?;
                let k = self.whole(self.arg(a, 0)?)?;
                self.factorial(k)
            }
            "ncr" | "npr" => {
                self.arity(name, a, 2, 2)?;
                let (n, k) = (self.whole(self.arg(a, 0)?)?, self.whole(self.arg(a, 1)?)?);
                if n < 0 || k < 0 || k > n || n > MAX_FACTORIAL {
                    return Err(format!("{name} needs 0 <= k <= n"));
                }
                let k = if name == "ncr" { k.min(n - k) } else { k };
                let mut v = self.ar.one();
                for i in 0..k {
                    v = self.ar.mul(&v, &self.ar.int(n - i))?;
                    if name == "ncr" {
                        v = self.ar.div(&v, &self.ar.int(i + 1))?;
                    }
                }
                let v = self.ar.round(&v)?;
                Ok(self.scalar(v))
            }
            "hypot" => {
                self.arity(name, a, 2, 2)?;
                let (x, y) = (self.arg(a, 0)?, self.arg(a, 1)?);
                if x.dim != y.dim {
                    return Err("hypot needs matching units".into());
                }
                let s = self
                    .ar
                    .add(&self.ar.mul(&x.v, &x.v)?, &self.ar.mul(&y.v, &y.v)?)?;
                Ok(Quantity {
                    v: self.ar.sqrt(&s)?,
                    dim: x.dim,
                    disp: x.disp.clone(),
                })
            }
            "deg" | "rad" => {
                self.arity(name, a, 1, 1)?;
                let x = self.plain_arg(a, 0)?;
                let pi = self.ar.pi();
                let k = self.ar.div(&self.ar.int(180), &pi)?;
                let v = if name == "deg" {
                    self.ar.mul(&x, &k)?
                } else {
                    self.ar.div(&x, &k)?
                };
                Ok(self.scalar(v))
            }
            "mod" => {
                self.arity(name, a, 2, 2)?;
                let (x, y) = (self.arg(a, 0)?, self.arg(a, 1)?);
                if x.dim != y.dim {
                    return Err("mod needs matching units".into());
                }
                let q = self.ar.div(&x.v, &y.v)?;
                let m = self.ar.mul(&y.v, &self.ar.floor(&q))?;
                Ok(Quantity {
                    v: self.ar.sub(&x.v, &m)?,
                    dim: x.dim,
                    disp: x.disp.clone(),
                })
            }
            "rol" | "ror" => {
                self.arity(name, a, 2, 2)?;
                let (x, n) = (self.whole(self.arg(a, 0)?)?, self.whole(self.arg(a, 1)?)?);
                let bits = self.opts.bits;
                let mask: u128 = if bits >= 128 {
                    u128::MAX
                } else {
                    (1u128 << bits) - 1
                };
                let u = (x as u128) & mask;
                let n = (n.rem_euclid(i128::from(bits))) as u32;
                let n = if name == "rol" { n } else { (bits - n) % bits };
                let r = if n == 0 {
                    u
                } else {
                    ((u << n) | (u >> (bits - n))) & mask
                };
                Ok(self.int_q(wrap(r as i128, bits, self.opts.signed)))
            }
            "popcount" => {
                self.arity(name, a, 1, 1)?;
                let x = self.whole(self.arg(a, 0)?)?;
                let mask: u128 = (1u128 << self.opts.bits) - 1;
                Ok(self.int_q(i128::from(((x as u128) & mask).count_ones())))
            }
            _ => self.finance(name, a),
        }
    }

    fn aggregate(&mut self, name: &str, a: &[Quantity]) -> R<Quantity> {
        self.arity(name, a, 1, usize::MAX)?;
        let mut acc = self.arg(a, 0)?.clone();
        for q in a.iter().skip(1) {
            acc = match name {
                "min" | "max" => {
                    if q.dim != acc.dim {
                        return Err(format!("{name} needs matching units"));
                    }
                    let c = self.ar.cmp(&q.v, &acc.v);
                    if (name == "min" && c.is_lt()) || (name == "max" && c.is_gt()) {
                        q.clone()
                    } else {
                        acc
                    }
                }
                "prod" => self.mul_q(&acc, q)?,
                _ => self.add_q(&acc, q, false)?,
            };
        }
        if matches!(name, "avg" | "mean") {
            let n = self.ar.int(a.len() as i128);
            acc.v = self.ar.div(&acc.v, &n)?;
        }
        Ok(acc)
    }

    pub fn show(&mut self, a: &Answer) -> R<String> {
        let q = &a.q;
        let plain = dimensionless(&q.dim) && q.disp.is_empty();
        let choice = a.base.unwrap_or(self.opts.base);
        let explicit = a.base.is_some();
        if plain && choice != 10 {
            match self.ar.as_i128(&q.v) {
                Some(v) => {
                    return Ok(in_base(
                        wrap(v, self.opts.bits, self.opts.signed),
                        choice,
                        self.opts.bits,
                    ));
                }
                None if explicit => {
                    return Err("only whole numbers can be written in another base".into());
                }
                None => {}
            }
        }
        if plain
            && self.opts.programmer
            && let Some(v) = self.ar.as_i128(&q.v)
        {
            return Ok(wrap(v, self.opts.bits, self.opts.signed).to_string());
        }
        let shown = self.units.shown_value(&mut self.ar, q)?;
        let n = self.ar.format(&shown, self.digits, self.opts.notation);
        if q.disp.is_empty() {
            Ok(n)
        } else {
            Ok(format!("{n} {}", self.units.label(&q.disp)))
        }
    }

    pub fn bases(&mut self, a: &Answer) -> Option<String> {
        if !(dimensionless(&a.q.dim) && a.q.disp.is_empty()) {
            return None;
        }
        let v = self.ar.as_i128(&a.q.v)?;
        let (bits, signed) = (self.opts.bits, self.opts.signed);
        let w = wrap(v, bits, signed);
        Some(format!(
            "HEX {}   DEC {w}   OCT {}   BIN {}",
            in_base(w, 16, bits),
            in_base(w, 8, bits),
            in_base(w, 2, bits)
        ))
    }
}

fn gcd(a: i128, b: i128) -> i128 {
    if b == 0 { a } else { gcd(b, a % b) }
}
