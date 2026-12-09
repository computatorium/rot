use crate::num::R;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Num(String),
    Int(u128),
    Id(String),
    Op(&'static str),
    Open,
    Close,
    Comma,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub at: usize,
    pub end: usize,
}

pub struct Lexed {
    pub tokens: Vec<Token>,
    pub comment: Option<usize>,
}

const OPS: &[&str] = &[
    "<<", ">>", "<=", ">=", "==", "!=", "->", "**", "+", "-", "*", "/", "^", "!", "%", "&", "|",
    "~", "<", ">", "=",
];

fn ident_start(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | '°' | '$' | '€' | '£' | '¥')
}

fn ident_part(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '°')
}

fn op_of(s: &str) -> Option<&'static str> {
    OPS.iter().find(|o| **o == s).copied()
}

pub fn lex(src: &str) -> R<Lexed> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut comment = None;
    let byte = |k: usize| chars.get(k).map_or(src.len(), |c| c.0);
    let at = |k: usize| chars.get(k).map_or('\0', |c| c.1);
    while i < chars.len() {
        let c = at(i);
        let start = byte(i);
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '#' || (c == '/' && at(i + 1) == '/') {
            comment = Some(start);
            break;
        }
        let push = |tok: Tok, next: usize, tokens: &mut Vec<Token>| {
            tokens.push(Token {
                tok,
                at: start,
                end: byte(next),
            });
        };
        if c.is_ascii_digit() || (c == '.' && at(i + 1).is_ascii_digit()) {
            let radix = match (c, at(i + 1)) {
                ('0', 'x' | 'X') => 16,
                ('0', 'b' | 'B') => 2,
                ('0', 'o' | 'O') => 8,
                _ => 10,
            };
            let mut j = i + 2;
            if radix != 10 && at(j).is_digit(radix) {
                let mut digits = String::new();
                while at(j).is_digit(radix) || at(j) == '_' {
                    if at(j) != '_' {
                        digits.push(at(j));
                    }
                    j += 1;
                }
                let v = u128::from_str_radix(&digits, radix)
                    .map_err(|_| format!("the number at column {} is too large", i + 1))?;
                push(Tok::Int(v), j, &mut tokens);
                i = j;
                continue;
            }
            let mut j = i;
            let mut s = String::new();
            while at(j).is_ascii_digit() || at(j) == '_' {
                if at(j) != '_' {
                    s.push(at(j));
                }
                j += 1;
            }
            if at(j) == '.' && !(at(j + 1) == '.') {
                s.push('.');
                j += 1;
                while at(j).is_ascii_digit() || at(j) == '_' {
                    if at(j) != '_' {
                        s.push(at(j));
                    }
                    j += 1;
                }
            }
            if matches!(at(j), 'e' | 'E') {
                let sign = matches!(at(j + 1), '+' | '-');
                let d = if sign { j + 2 } else { j + 1 };
                if at(d).is_ascii_digit() {
                    s.push('e');
                    if sign {
                        s.push(at(j + 1));
                    }
                    j = d;
                    while at(j).is_ascii_digit() {
                        s.push(at(j));
                        j += 1;
                    }
                }
            }
            if s.starts_with('.') {
                s.insert(0, '0');
            }
            push(Tok::Num(s), j, &mut tokens);
            i = j;
            continue;
        }
        if ident_start(c) {
            let mut j = i + 1;
            while ident_part(at(j)) {
                j += 1;
            }
            let name = src.get(start..byte(j)).unwrap_or_default().to_string();
            push(Tok::Id(name), j, &mut tokens);
            i = j;
            continue;
        }
        let two: String = [c, at(i + 1)].iter().collect();
        if let Some(op) = op_of(&two).filter(|_| i + 1 < chars.len()) {
            push(Tok::Op(op), i + 2, &mut tokens);
            i += 2;
            continue;
        }
        let one = c.to_string();
        if let Some(op) = op_of(&one) {
            push(Tok::Op(op), i + 1, &mut tokens);
            i += 1;
            continue;
        }
        let tok = match c {
            '(' => Tok::Open,
            ')' => Tok::Close,
            ',' | ';' => Tok::Comma,
            '×' | '·' | '⋅' => Tok::Op("*"),
            '÷' => Tok::Op("/"),
            '−' => Tok::Op("-"),
            '→' => Tok::Op("->"),
            '≤' => Tok::Op("<="),
            '≥' => Tok::Op(">="),
            '≠' => Tok::Op("!="),
            '√' => Tok::Id("sqrt".into()),
            '²' | '³' => {
                let n = if c == '²' { "2" } else { "3" };
                push(Tok::Op("^"), i + 1, &mut tokens);
                push(Tok::Num(n.into()), i + 1, &mut tokens);
                i += 1;
                continue;
            }
            _ => return Err(format!("unexpected {c:?} at column {}", i + 1)),
        };
        push(tok, i + 1, &mut tokens);
        i += 1;
    }
    Ok(Lexed { tokens, comment })
}

#[derive(Clone, Debug)]
pub enum Node {
    Num(String),
    Int(u128),
    Var(String),
    Neg(Box<Node>),
    BitNot(Box<Node>),
    Bin(&'static str, Box<Node>, Box<Node>),
    Implicit(Box<Node>, Box<Node>),
    Percent(Box<Node>),
    Fact(Box<Node>),
    Call(String, Vec<Node>),
    Convert(Box<Node>, Box<Node>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Expr(Node),
    Assign(String, Node),
    Define(String, Vec<String>, Node),
}

const KEYWORDS: [&str; 6] = ["to", "mod", "and", "or", "xor", "not"];
const CONTINUE: [&str; 8] = ["*", "/", "^", "&", "|", "<<", ">>", "+"];

struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    column: Vec<usize>,
    is_fn: &'a dyn Fn(&str) -> bool,
}

type P = R<Node>;

fn boxed(n: Node) -> Box<Node> {
    Box::new(n)
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }

    fn col(&self) -> usize {
        self.column
            .get(self.pos)
            .copied()
            .or_else(|| self.column.last().copied())
            .unwrap_or(1)
    }

    fn fail<T>(&self, what: &str) -> R<T> {
        Err(format!("{what} at column {}", self.col()))
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Op(o)) if *o == op) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_word(&mut self, w: &str) -> bool {
        if matches!(self.peek(), Some(Tok::Id(i)) if i == w) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn starts_atom(&self) -> bool {
        match self.peek() {
            Some(Tok::Num(_) | Tok::Int(_) | Tok::Open) => true,
            Some(Tok::Id(i)) => !KEYWORDS.contains(&i.as_str()),
            _ => false,
        }
    }

    fn expr(&mut self) -> P {
        let mut lhs = self.compare()?;
        loop {
            if self.eat_op("->") || self.eat_word("to") {
                let target = self.product()?;
                lhs = Node::Convert(boxed(lhs), boxed(target));
            } else {
                return Ok(lhs);
            }
        }
    }

    fn compare(&mut self) -> P {
        let lhs = self.bit_or()?;
        for op in ["==", "!=", "<=", ">=", "<", ">"] {
            if self.eat_op(op) {
                let rhs = self.bit_or()?;
                return Ok(Node::Bin(op_name(op), boxed(lhs), boxed(rhs)));
            }
        }
        Ok(lhs)
    }

    fn bit_or(&mut self) -> P {
        let mut lhs = self.bit_and()?;
        loop {
            let op = if self.eat_op("|") || self.eat_word("or") {
                "|"
            } else if self.eat_word("xor") {
                "xor"
            } else {
                return Ok(lhs);
            };
            let rhs = self.bit_and()?;
            lhs = Node::Bin(op, boxed(lhs), boxed(rhs));
        }
    }

    fn bit_and(&mut self) -> P {
        let mut lhs = self.shift()?;
        while self.eat_op("&") || self.eat_word("and") {
            let rhs = self.shift()?;
            lhs = Node::Bin("&", boxed(lhs), boxed(rhs));
        }
        Ok(lhs)
    }

    fn shift(&mut self) -> P {
        let mut lhs = self.sum()?;
        loop {
            let op = if self.eat_op("<<") {
                "<<"
            } else if self.eat_op(">>") {
                ">>"
            } else {
                return Ok(lhs);
            };
            let rhs = self.sum()?;
            lhs = Node::Bin(op, boxed(lhs), boxed(rhs));
        }
    }

    fn sum(&mut self) -> P {
        let mut lhs = self.product()?;
        loop {
            let op = if self.eat_op("+") {
                "+"
            } else if self.eat_op("-") {
                "-"
            } else {
                return Ok(lhs);
            };
            let rhs = self.product()?;
            lhs = Node::Bin(op, boxed(lhs), boxed(rhs));
        }
    }

    fn product(&mut self) -> P {
        let mut lhs = self.chain()?;
        loop {
            let op = if self.eat_op("*") {
                "*"
            } else if self.eat_op("/") {
                "/"
            } else if self.eat_word("mod") {
                "mod"
            } else {
                return Ok(lhs);
            };
            let rhs = self.chain()?;
            lhs = Node::Bin(op, boxed(lhs), boxed(rhs));
        }
    }

    fn chain(&mut self) -> P {
        let mut lhs = self.unary()?;
        while self.starts_atom() {
            let rhs = self.power()?;
            lhs = Node::Implicit(boxed(lhs), boxed(rhs));
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> P {
        if self.eat_op("-") {
            return Ok(Node::Neg(boxed(self.unary()?)));
        }
        if self.eat_op("+") {
            return self.unary();
        }
        if self.eat_op("~") || self.eat_word("not") {
            return Ok(Node::BitNot(boxed(self.unary()?)));
        }
        self.power()
    }

    fn power(&mut self) -> P {
        let base = self.postfix()?;
        if self.eat_op("^") || self.eat_op("**") {
            let exp = self.unary()?;
            return Ok(Node::Bin("^", boxed(base), boxed(exp)));
        }
        Ok(base)
    }

    fn postfix(&mut self) -> P {
        let mut n = self.atom()?;
        loop {
            if self.eat_op("!") {
                n = Node::Fact(boxed(n));
            } else if self.eat_op("%") {
                n = Node::Percent(boxed(n));
            } else {
                return Ok(n);
            }
        }
    }

    fn atom(&mut self) -> P {
        match self.peek().cloned() {
            Some(Tok::Num(s)) => {
                self.pos += 1;
                Ok(Node::Num(s))
            }
            Some(Tok::Int(v)) => {
                self.pos += 1;
                Ok(Node::Int(v))
            }
            Some(Tok::Open) => {
                self.pos += 1;
                let e = self.expr()?;
                if !matches!(self.peek(), Some(Tok::Close)) {
                    return self.fail("expected ')'");
                }
                self.pos += 1;
                Ok(e)
            }
            Some(Tok::Id(name)) => {
                self.pos += 1;
                if matches!(self.peek(), Some(Tok::Open)) {
                    self.pos += 1;
                    let mut args = Vec::new();
                    if matches!(self.peek(), Some(Tok::Close)) {
                        self.pos += 1;
                        return Ok(Node::Call(name, args));
                    }
                    loop {
                        args.push(self.expr()?);
                        match self.peek() {
                            Some(Tok::Comma) => self.pos += 1,
                            Some(Tok::Close) => {
                                self.pos += 1;
                                return Ok(Node::Call(name, args));
                            }
                            _ => return self.fail("expected ',' or ')'"),
                        }
                    }
                }
                if (self.is_fn)(&name) && self.starts_atom() {
                    let arg = self.unary()?;
                    return Ok(Node::Call(name, vec![arg]));
                }
                Ok(Node::Var(name))
            }
            Some(_) => self.fail("unexpected symbol"),
            None => self.fail("the expression ends too soon"),
        }
    }
}

fn op_name(op: &str) -> &'static str {
    match op {
        "==" => "==",
        "!=" => "!=",
        "<=" => "<=",
        ">=" => ">=",
        "<" => "<",
        _ => ">",
    }
}

fn define_split(toks: &[Token]) -> Option<(String, Vec<String>, usize)> {
    let Some(Tok::Id(name)) = toks.first().map(|t| &t.tok) else {
        return None;
    };
    if !matches!(toks.get(1).map(|t| &t.tok), Some(Tok::Open)) {
        return None;
    }
    let mut params = Vec::new();
    let mut k = 2;
    if matches!(toks.get(k).map(|t| &t.tok), Some(Tok::Close)) {
        k += 1;
    } else {
        loop {
            let Some(Tok::Id(p)) = toks.get(k).map(|t| &t.tok) else {
                return None;
            };
            params.push(p.clone());
            k += 1;
            match toks.get(k).map(|t| &t.tok) {
                Some(Tok::Comma) => k += 1,
                Some(Tok::Close) => {
                    k += 1;
                    break;
                }
                _ => return None,
            }
        }
    }
    matches!(toks.get(k).map(|t| &t.tok), Some(Tok::Op("="))).then(|| (name.clone(), params, k + 1))
}

pub fn parse(src: &str, is_fn: &dyn Fn(&str) -> bool) -> R<Option<Stmt>> {
    let lexed = lex(src)?;
    let mut toks = lexed.tokens;
    if toks.is_empty() {
        return Ok(None);
    }
    let column_of = |at: usize| src.get(..at).map_or(0, |s| s.chars().count()) + 1;
    if let Some(Tok::Op(o)) = toks.first().map(|t| &t.tok)
        && CONTINUE.contains(o)
    {
        toks.insert(
            0,
            Token {
                tok: Tok::Id("ans".into()),
                at: 0,
                end: 0,
            },
        );
    }
    let column: Vec<usize> = toks.iter().map(|t| column_of(t.at)).collect();
    let run = |from: usize| -> R<Node> {
        let mut end = toks.len();
        if matches!(toks.last().map(|t| &t.tok), Some(Tok::Op("="))) && end > from {
            end -= 1;
        }
        let slice = toks.get(from..end).unwrap_or_default();
        let mut p = Parser {
            toks: slice,
            pos: 0,
            column: column.get(from..end).unwrap_or_default().to_vec(),
            is_fn,
        };
        let n = p.expr()?;
        if p.pos < slice.len() {
            return p.fail("unexpected input");
        }
        Ok(n)
    };
    if let Some((name, params, from)) = define_split(&toks) {
        return Ok(Some(Stmt::Define(name, params, run(from)?)));
    }
    if let (Some(Tok::Id(name)), Some(Tok::Op("="))) =
        (toks.first().map(|t| &t.tok), toks.get(1).map(|t| &t.tok))
    {
        return Ok(Some(Stmt::Assign(name.clone(), run(2)?)));
    }
    Ok(Some(Stmt::Expr(run(0)?)))
}
