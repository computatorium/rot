use crate::field::Field;
use crate::library::Track;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Literal(String),
    Field { field: Field, pad: usize },
    Optional(Vec<Piece>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pieces: Vec<Piece>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("%{0}% is not a field Music knows")]
    Unknown(String),
    #[error("a % is not closed")]
    Percent,
    #[error("a [ is not closed")]
    Bracket,
    #[error("a stray ]")]
    Stray,
}

fn parse_pieces(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    depth: usize,
) -> Result<Vec<Piece>, TemplateError> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let flush = |lit: &mut String, out: &mut Vec<Piece>| {
        if !lit.is_empty() {
            out.push(Piece::Literal(std::mem::take(lit)));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '%' => {
                flush(&mut lit, &mut out);
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('%') => break,
                        Some(c) => name.push(c),
                        None => return Err(TemplateError::Percent),
                    }
                }
                if name.is_empty() {
                    lit.push('%');
                    continue;
                }
                let (key, pad) = match name.split_once(':') {
                    Some((k, p)) => (k.to_owned(), p.parse::<usize>().unwrap_or(0)),
                    None => (name.clone(), 0),
                };
                let field = Field::from_key(&key).ok_or(TemplateError::Unknown(key))?;
                out.push(Piece::Field { field, pad });
            }
            '[' => {
                flush(&mut lit, &mut out);
                let inner = parse_pieces(chars, depth + 1)?;
                out.push(Piece::Optional(inner));
            }
            ']' if depth > 0 => {
                flush(&mut lit, &mut out);
                return Ok(out);
            }
            ']' => return Err(TemplateError::Stray),
            '\\' => {
                if let Some(n) = chars.next() {
                    lit.push(n);
                }
            }
            c => lit.push(c),
        }
    }
    if depth > 0 {
        return Err(TemplateError::Bracket);
    }
    flush(&mut lit, &mut out);
    Ok(out)
}

fn render(pieces: &[Piece], t: &Track<'_>, complete: &mut bool) -> String {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Literal(s) => out.push_str(s),
            Piece::Field { field, pad } => {
                let v = file_component(&field.text(t));
                if v.is_empty() {
                    *complete = false;
                }
                if *pad > 0 && !v.is_empty() {
                    out.push_str(&format!("{v:0>pad$}", pad = *pad));
                } else {
                    out.push_str(&v);
                }
            }
            Piece::Optional(inner) => {
                let mut ok = true;
                let s = render(inner, t, &mut ok);
                if ok {
                    out.push_str(&s);
                }
            }
        }
    }
    out
}

impl Template {
    pub fn parse(text: &str) -> Result<Template, TemplateError> {
        Ok(Template {
            pieces: parse_pieces(&mut text.chars().peekable(), 0)?,
        })
    }

    pub fn apply(&self, t: &Track<'_>) -> String {
        let mut complete = true;
        render(&self.pieces, t, &mut complete)
    }
}

pub fn file_component(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() || c == ':' {
                '_'
            } else {
                c
            }
        })
        .collect();
    let t = cleaned.trim().trim_matches('.');
    t.chars().take(180).collect::<String>().trim().to_owned()
}
