use crate::field::{Field, Kind, parse_date};
use crate::library::{Art, Format, Track, values};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Has,
    Eq,
    Gt,
    Ge,
    Lt,
    Le,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    All,
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Text(String),
    Field(Field, Cmp, String),
    Range(Field, f64, f64),
    Missing(Field),
    Present(Field),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    #[error("a closing parenthesis is missing")]
    Unclosed,
    #[error("unexpected closing parenthesis")]
    Stray,
    #[error("a quote is not closed")]
    Quote,
    #[error("{0} needs a number, a duration or a date after the comparison")]
    Number(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Open,
    Close,
    Or,
    And,
    Not,
    Word { text: String, quoted: bool },
}

fn tokenize(input: &str) -> Result<Vec<Token>, QueryError> {
    let mut out = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '(' => {
                chars.next();
                out.push(Token::Open);
            }
            ')' => {
                chars.next();
                out.push(Token::Close);
            }
            '|' => {
                chars.next();
                out.push(Token::Or);
            }
            '&' => {
                chars.next();
                out.push(Token::And);
            }
            '!' => {
                chars.next();
                out.push(Token::Not);
            }
            _ => {
                let mut text = String::new();
                let mut quoted = false;
                while let Some(&c) = chars.peek() {
                    if c == '"' {
                        chars.next();
                        quoted = true;
                        let mut closed = false;
                        for q in chars.by_ref() {
                            if q == '"' {
                                closed = true;
                                break;
                            }
                            text.push(q);
                        }
                        if !closed {
                            return Err(QueryError::Quote);
                        }
                    } else if c.is_whitespace() || c == '(' || c == ')' {
                        break;
                    } else {
                        chars.next();
                        text.push(c);
                    }
                }
                out.push(match text.as_str() {
                    "OR" if !quoted => Token::Or,
                    "AND" if !quoted => Token::And,
                    "NOT" if !quoted => Token::Not,
                    _ => Token::Word { text, quoted },
                });
            }
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn or(&mut self) -> Result<Expr, QueryError> {
        let mut parts = vec![self.and()?];
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            parts.push(self.and()?);
        }
        Ok(if parts.len() == 1 {
            parts.pop().unwrap_or(Expr::All)
        } else {
            Expr::Or(parts)
        })
    }

    fn and(&mut self) -> Result<Expr, QueryError> {
        let mut parts = Vec::new();
        loop {
            match self.peek() {
                None | Some(Token::Or | Token::Close) => break,
                Some(Token::And) => {
                    self.at += 1;
                }
                Some(_) => parts.push(self.unary()?),
            }
        }
        Ok(match parts.len() {
            0 => Expr::All,
            1 => parts.pop().unwrap_or(Expr::All),
            _ => Expr::And(parts),
        })
    }

    fn unary(&mut self) -> Result<Expr, QueryError> {
        match self.peek().cloned() {
            Some(Token::Not) => {
                self.at += 1;
                Ok(Expr::Not(Box::new(self.unary()?)))
            }
            Some(Token::Open) => {
                self.at += 1;
                let inner = self.or()?;
                if self.peek() != Some(&Token::Close) {
                    return Err(QueryError::Unclosed);
                }
                self.at += 1;
                Ok(inner)
            }
            Some(Token::Close) => Err(QueryError::Stray),
            Some(Token::Word { text, .. }) => {
                self.at += 1;
                term(&text)
            }
            _ => Ok(Expr::All),
        }
    }
}

fn split_cmp(value: &str) -> (Cmp, &str) {
    for (p, c) in [
        (">=", Cmp::Ge),
        ("<=", Cmp::Le),
        (">", Cmp::Gt),
        ("<", Cmp::Lt),
        ("=", Cmp::Eq),
    ] {
        if let Some(rest) = value.strip_prefix(p) {
            return (c, rest);
        }
    }
    (Cmp::Has, value)
}

pub fn parse_number(kind: Kind, text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_lowercase();
    match kind {
        Kind::Duration => {
            let mut total = 0.0;
            for part in t.split(':') {
                total = total * 60.0 + part.parse::<f64>().ok()?;
            }
            Some(total)
        }
        Kind::Bytes => {
            let (num, unit) = t.split_at(t.find(|c: char| c.is_alphabetic()).unwrap_or(t.len()));
            let scale = match unit.trim() {
                "" | "b" => 1.0,
                "k" | "kb" | "kib" => 1024.0,
                "m" | "mb" | "mib" => 1024.0 * 1024.0,
                "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
                _ => return None,
            };
            Some(num.trim().parse::<f64>().ok()? * scale)
        }
        Kind::Date => t
            .parse::<f64>()
            .ok()
            .or_else(|| parse_date(&t).map(|d| d as f64)),
        Kind::Hertz => {
            let n = t.trim_end_matches("khz").trim_end_matches("hz").trim();
            let v = n.parse::<f64>().ok()?;
            Some(if t.ends_with("khz") { v * 1000.0 } else { v })
        }
        _ => t.trim_end_matches("db").trim().parse().ok(),
    }
}

fn term(word: &str) -> Result<Expr, QueryError> {
    let Some((key, value)) = word.split_once(':') else {
        return Ok(Expr::Text(word.to_owned()));
    };
    let lower = key.to_ascii_lowercase();
    if lower == "has" || lower == "missing" {
        return Ok(match Field::from_key(value) {
            Some(f) if lower == "has" => Expr::Present(f),
            Some(f) => Expr::Missing(f),
            None => Expr::Text(word.to_owned()),
        });
    }
    let Some(field) = Field::from_key(key) else {
        return Ok(Expr::Text(word.to_owned()));
    };
    let (cmp, rest) = split_cmp(value);
    let kind = field.kind();
    if kind.numeric() {
        if let Some((a, b)) = rest.split_once("..").filter(|_| cmp == Cmp::Has) {
            let lo = parse_number(kind, a).ok_or(QueryError::Number(field.info().title))?;
            let hi = parse_number(kind, b).ok_or(QueryError::Number(field.info().title))?;
            return Ok(Expr::Range(field, lo.min(hi), lo.max(hi)));
        }
        if rest.is_empty() {
            return Ok(Expr::Present(field));
        }
        parse_number(kind, rest).ok_or(QueryError::Number(field.info().title))?;
        let cmp = if cmp == Cmp::Has { Cmp::Eq } else { cmp };
        return Ok(Expr::Field(field, cmp, rest.to_owned()));
    }
    if rest.is_empty() {
        return Ok(Expr::Missing(field));
    }
    Ok(Expr::Field(field, cmp, rest.to_owned()))
}

pub fn parse(input: &str) -> Result<Expr, QueryError> {
    let tokens = tokenize(input)?;
    let mut p = Parser { tokens, at: 0 };
    let e = p.or()?;
    if p.peek() == Some(&Token::Close) {
        return Err(QueryError::Stray);
    }
    Ok(e)
}

fn fold(s: &str) -> String {
    s.to_lowercase()
}

fn words_match(haystack: &str, needle: &str) -> bool {
    fold(haystack).contains(needle)
}

fn text_hit(t: &Track<'_>, needle: &str) -> bool {
    [
        t.title(),
        t.artist(),
        t.album_artist(),
        t.album(),
        t.genre(),
        t.text(t.rec.composer),
        t.text(t.rec.comment),
    ]
    .iter()
    .any(|h| words_match(h, needle))
}

fn present(field: Field, t: &Track<'_>) -> bool {
    match field {
        Field::Art => t.rec.art != Art::None,
        f if f.kind().numeric() => f.number(t).is_some_and(|n| n != 0.0),
        f => !f.text(t).is_empty(),
    }
}

fn numeric(field: Field, cmp: Cmp, wanted: &str, t: &Track<'_>) -> bool {
    let Some(want) = parse_number(field.kind(), wanted) else {
        return false;
    };
    let have = field.number(t).unwrap_or(0.0);
    match cmp {
        Cmp::Has | Cmp::Eq => (have - want).abs() < 1e-9,
        Cmp::Gt => have > want,
        Cmp::Ge => have >= want,
        Cmp::Lt => have < want,
        Cmp::Le => have <= want,
    }
}

fn textual(field: Field, cmp: Cmp, wanted: &str, t: &Track<'_>) -> bool {
    let want = fold(wanted);
    let candidates: Vec<String> = match field {
        Field::Artist | Field::AlbumArtist | Field::Genre | Field::Composer => {
            let joined = match field {
                Field::Artist => t.artist(),
                Field::AlbumArtist => t.album_artist(),
                Field::Genre => t.genre(),
                _ => t.text(t.rec.composer),
            };
            values(joined).map(fold).collect()
        }
        Field::Format => {
            let f = Format::from_name(wanted);
            return f.is_some_and(|f| f == t.rec.format) == (cmp != Cmp::Gt);
        }
        _ => vec![fold(&field.text(t))],
    };
    match cmp {
        Cmp::Eq => candidates.contains(&want),
        Cmp::Gt | Cmp::Ge => candidates.iter().any(|c| c.as_str() > want.as_str()),
        Cmp::Lt | Cmp::Le => candidates.iter().any(|c| c.as_str() < want.as_str()),
        Cmp::Has => candidates.iter().any(|c| c.contains(&want)),
    }
}

impl Expr {
    pub fn matches(&self, t: &Track<'_>) -> bool {
        match self {
            Expr::All => true,
            Expr::And(v) => v.iter().all(|e| e.matches(t)),
            Expr::Or(v) => v.iter().any(|e| e.matches(t)),
            Expr::Not(e) => !e.matches(t),
            Expr::Text(s) => text_hit(t, &fold(s)),
            Expr::Missing(f) => !present(*f, t),
            Expr::Present(f) => present(*f, t),
            Expr::Range(f, lo, hi) => f.number(t).is_some_and(|n| n >= *lo && n <= *hi),
            Expr::Field(f, c, v) if f.kind().numeric() => numeric(*f, *c, v, t),
            Expr::Field(f, c, v) => textual(*f, *c, v, t),
        }
    }
}
