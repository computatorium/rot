use crate::engine::Engine;
use crate::num::{Num, R};
use crate::units::Quantity;

const ITERATIONS: usize = 200;
const PERIOD_LIMIT: i128 = 100_000;

impl Engine {
    fn money(&self, a: &[Quantity], i: usize, like: &Quantity) -> R<Num> {
        match a.get(i) {
            Some(q) if q.dim == like.dim => Ok(q.v.clone()),
            Some(_) => Err("the amounts must use the same unit".into()),
            None => Ok(self.ar.zero()),
        }
    }

    fn timing(&self, a: &[Quantity], i: usize) -> R<Num> {
        match a.get(i) {
            Some(_) => self.plain_arg(a, i),
            None => Ok(self.ar.zero()),
        }
    }

    fn like(&self, v: Num, like: &Quantity) -> Quantity {
        Quantity {
            v,
            dim: like.dim,
            disp: like.disp.clone(),
        }
    }

    fn plain_q(&self, v: Num) -> Quantity {
        Quantity {
            v,
            dim: [0; crate::units::DIMS],
            disp: Vec::new(),
        }
    }

    fn growth(&mut self, r: &Num, n: &Num) -> R<Num> {
        let base = self.ar.add(&self.ar.one(), r)?;
        self.ar.pow(&base, n)
    }

    fn annuity(&mut self, r: &Num, n: &Num, t: &Num) -> R<Num> {
        if self.ar.is_zero(r) {
            return Ok(n.clone());
        }
        let g = self.growth(r, n)?;
        let top = self.ar.sub(&g, &self.ar.one())?;
        let ratio = self.ar.div(&top, r)?;
        let early = self.ar.add(&self.ar.one(), &self.ar.mul(r, t)?)?;
        self.ar.mul(&ratio, &early)
    }

    fn balance(&mut self, r: &Num, n: &Num, pmt: &Num, pv: &Num, fv: &Num, t: &Num) -> R<Num> {
        let g = self.growth(r, n)?;
        let ann = self.annuity(r, n, t)?;
        let sum = self
            .ar
            .add(&self.ar.mul(pv, &g)?, &self.ar.mul(pmt, &ann)?)?;
        self.ar.add(&sum, fv)
    }

    fn secant(&mut self, f: &dyn Fn(&mut Engine, &Num) -> R<Num>, x0: Num, x1: Num) -> R<Num> {
        let tol = self.ar.parse(&format!("1e-{}", self.digits + 3))?;
        let (mut a, mut b) = (x0, x1);
        let mut fa = f(self, &a)?;
        let mut fb = f(self, &b)?;
        for _ in 0..ITERATIONS {
            let slope = self.ar.sub(&fb, &fa)?;
            if self.ar.is_zero(&slope) {
                return Ok(b);
            }
            let step = self
                .ar
                .mul(&fb, &self.ar.div(&self.ar.sub(&b, &a)?, &slope)?)?;
            let c = self.ar.sub(&b, &step)?;
            let moved = self.ar.abs(&self.ar.sub(&c, &b)?);
            a = b;
            fa = fb;
            b = c;
            fb = f(self, &b)?;
            if self.ar.cmp(&moved, &tol).is_lt() {
                return Ok(b);
            }
        }
        Err("no solution was found".into())
    }

    fn series(&mut self, r: &Num, flows: &[Num], first: i128) -> R<Num> {
        let mut total = self.ar.zero();
        for (i, v) in flows.iter().enumerate() {
            let n = self.ar.int(first + i as i128);
            let g = self.growth(r, &n)?;
            total = self.ar.add(&total, &self.ar.div(v, &g)?)?;
        }
        Ok(total)
    }

    pub(crate) fn finance(&mut self, name: &str, a: &[Quantity]) -> R<Quantity> {
        match name {
            "pmt" | "pv" | "fv" => {
                self.arity(name, a, 3, 5)?;
                let like = self.arg(a, 2)?.clone();
                let (r, n) = (self.plain_arg(a, 0)?, self.plain_arg(a, 1)?);
                let third = like.v.clone();
                let other = self.money(a, 3, &like)?;
                let t = self.timing(a, 4)?;
                let g = self.growth(&r, &n)?;
                let ann = self.annuity(&r, &n, &t)?;
                let v = match name {
                    "fv" => {
                        let sum = self
                            .ar
                            .add(&self.ar.mul(&other, &g)?, &self.ar.mul(&third, &ann)?)?;
                        self.ar.neg(&sum)
                    }
                    "pv" => {
                        let sum = self.ar.add(&other, &self.ar.mul(&third, &ann)?)?;
                        self.ar.neg(&self.ar.div(&sum, &g)?)
                    }
                    _ => {
                        let sum = self.ar.add(&other, &self.ar.mul(&third, &g)?)?;
                        self.ar.neg(&self.ar.div(&sum, &ann)?)
                    }
                };
                Ok(self.like(v, &like))
            }
            "nper" => {
                self.arity(name, a, 3, 5)?;
                let like = self.arg(a, 1)?.clone();
                let r = self.plain_arg(a, 0)?;
                let pmt = like.v.clone();
                let pv = self.money(a, 2, &like)?;
                let fv = self.money(a, 3, &like)?;
                let t = self.timing(a, 4)?;
                if self.ar.is_zero(&r) {
                    let s = self.ar.add(&pv, &fv)?;
                    let v = self.ar.neg(&self.ar.div(&s, &pmt)?);
                    return Ok(self.plain_q(v));
                }
                let early = self.ar.add(&self.ar.one(), &self.ar.mul(&r, &t)?)?;
                let p = self.ar.mul(&pmt, &early)?;
                let top = self.ar.sub(&p, &self.ar.mul(&fv, &r)?)?;
                let bottom = self.ar.add(&p, &self.ar.mul(&pv, &r)?)?;
                let ratio = self.ar.div(&top, &bottom)?;
                let num = self.ar.ln(&ratio)?;
                let den = self.ar.ln(&self.ar.add(&self.ar.one(), &r)?)?;
                let v = self.ar.div(&num, &den)?;
                Ok(self.plain_q(v))
            }
            "rate" => {
                self.arity(name, a, 3, 5)?;
                let like = self.arg(a, 1)?.clone();
                let n = self.plain_arg(a, 0)?;
                let pmt = like.v.clone();
                let pv = self.money(a, 2, &like)?;
                let fv = self.money(a, 3, &like)?;
                let t = self.timing(a, 4)?;
                let f = move |e: &mut Engine, r: &Num| e.balance(r, &n, &pmt, &pv, &fv, &t);
                let x0 = self.ar.parse("0.05")?;
                let x1 = self.ar.parse("0.1")?;
                let v = self.secant(&f, x0, x1)?;
                Ok(self.plain_q(v))
            }
            "npv" => {
                self.arity(name, a, 2, usize::MAX)?;
                let like = self.arg(a, 1)?.clone();
                let r = self.plain_arg(a, 0)?;
                let mut flows = Vec::new();
                for i in 1..a.len() {
                    flows.push(self.money(a, i, &like)?);
                }
                let v = self.series(&r, &flows, 1)?;
                Ok(self.like(v, &like))
            }
            "irr" => {
                self.arity(name, a, 2, usize::MAX)?;
                let like = self.arg(a, 0)?.clone();
                let mut flows = Vec::new();
                for i in 0..a.len() {
                    flows.push(self.money(a, i, &like)?);
                }
                let f = move |e: &mut Engine, r: &Num| e.series(r, &flows, 0);
                let x0 = self.ar.parse("0.1")?;
                let x1 = self.ar.parse("0.2")?;
                let v = self.secant(&f, x0, x1)?;
                Ok(self.plain_q(v))
            }
            "sln" | "syd" | "ddb" => self.depreciation(name, a),
            "effect" | "nominal" => {
                self.arity(name, a, 2, 2)?;
                let (x, n) = (self.plain_arg(a, 0)?, self.plain_arg(a, 1)?);
                let v = if name == "effect" {
                    let per = self.ar.add(&self.ar.one(), &self.ar.div(&x, &n)?)?;
                    let grown = self.ar.pow(&per, &n)?;
                    self.ar.sub(&grown, &self.ar.one())?
                } else {
                    let g = self.ar.add(&self.ar.one(), &x)?;
                    let root = self.ar.pow(&g, &self.ar.div(&self.ar.one(), &n)?)?;
                    self.ar.mul(&n, &self.ar.sub(&root, &self.ar.one())?)?
                };
                Ok(self.plain_q(v))
            }
            _ => Err(format!("unknown function '{name}'")),
        }
    }

    fn depreciation(&mut self, name: &str, a: &[Quantity]) -> R<Quantity> {
        let (lo, hi) = match name {
            "sln" => (3, 3),
            "syd" => (4, 4),
            _ => (4, 5),
        };
        self.arity(name, a, lo, hi)?;
        let like = self.arg(a, 0)?.clone();
        let cost = like.v.clone();
        let salvage = self.money(a, 1, &like)?;
        let life = self.plain_arg(a, 2)?;
        let base = self.ar.sub(&cost, &salvage)?;
        let v = match name {
            "sln" => self.ar.div(&base, &life)?,
            "syd" => {
                let per = self.plain_arg(a, 3)?;
                let left = self.ar.add(&self.ar.sub(&life, &per)?, &self.ar.one())?;
                let top = self.ar.mul(&self.ar.mul(&base, &left)?, &self.ar.int(2))?;
                let bottom = self.ar.mul(&life, &self.ar.add(&life, &self.ar.one())?)?;
                self.ar.div(&top, &bottom)?
            }
            _ => {
                let period = self.plain_arg(a, 3)?;
                if self.ar.cmp(&period, &self.ar.int(PERIOD_LIMIT)).is_gt() {
                    return Err("the period is too large".into());
                }
                let factor = if a.len() > 4 {
                    self.plain_arg(a, 4)?
                } else {
                    self.ar.int(2)
                };
                let rate = self.ar.div(&factor, &life)?;
                let mut spent = self.ar.zero();
                let mut dep = self.ar.zero();
                let mut i = self.ar.one();
                while self.ar.cmp(&i, &period).is_le() {
                    let book = self.ar.sub(&cost, &spent)?;
                    let cap = self.ar.sub(&base, &spent)?;
                    let want = self.ar.mul(&book, &rate)?;
                    dep = if self.ar.cmp(&want, &cap).is_lt() {
                        want
                    } else {
                        cap
                    };
                    if self.ar.is_negative(&dep) {
                        dep = self.ar.zero();
                    }
                    spent = self.ar.add(&spent, &dep)?;
                    i = self.ar.add(&i, &self.ar.one())?;
                }
                dep
            }
        };
        Ok(self.like(v, &like))
    }
}
