use std::fmt::{self, Write};
use std::ops::Range;
use std::rc::Rc;

use rot_text::Align;
use rot_theme::Rgba;

use super::rich::{CharStyle, ListKind, Para, RichText, SizeStep};

pub const RICH_MIME: &str = "application/x-rot-rich-text";

pub const HTML_MIME: &str = "text/html";

const GENERATOR: &str = "rot-rich 1";

const STYLE: &str = "body{white-space:pre-wrap}.small{font-size:.833em}.large{font-size:1.2em}.larger{font-size:1.44em}.huge{font-size:1.728em}ul.check{list-style:none}ul.check li::before{content:\"\\2610  \"}ul.check li.done::before{content:\"\\2611  \"}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HtmlError {
    NotRich,
    Unclosed(&'static str),
    Unexpected { at: usize, found: String },
    BadValue { at: usize, what: &'static str },
}

impl fmt::Display for HtmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HtmlError::NotRich => write!(f, "not a Rot rich-text document ({GENERATOR})"),
            HtmlError::Unclosed(t) => write!(f, "<{t}> is not closed"),
            HtmlError::Unexpected { at, found } => write!(f, "unexpected {found:?} at byte {at}"),
            HtmlError::BadValue { at, what } => write!(f, "invalid {what} at byte {at}"),
        }
    }
}

impl std::error::Error for HtmlError {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichDocument {
    pub title: String,
    pub meta: Vec<(String, String)>,
    pub body: RichText,
}

impl RichDocument {
    pub fn meta(&self, name: &str) -> impl Iterator<Item = &str> {
        self.meta
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

fn escape(out: &mut String, s: &str, attr: bool) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            c if forbidden(c) => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
}

fn forbidden(c: char) -> bool {
    c.is_control() && c != '\t'
}

fn css_string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('\'');
    for c in s.chars() {
        if c == '\'' || c == '\\' {
            o.push('\\');
        }
        o.push(c);
    }
    o.push('\'');
    o
}

fn open_tags(out: &mut String, s: &CharStyle) -> Vec<&'static str> {
    let mut closes = Vec::new();
    if let Some(l) = &s.link {
        out.push_str("<a href=\"");
        escape(out, l, true);
        out.push_str("\">");
        closes.push("a");
    }
    for (on, t) in [
        (s.bold, "b"),
        (s.italic, "i"),
        (s.underline, "u"),
        (s.strike, "s"),
    ] {
        if on {
            let _ = write!(out, "<{t}>");
            closes.push(t);
        }
    }
    let mut style = Vec::new();
    if let Some(c) = s.color {
        style.push(format!("color:{}", c.hex()));
    }
    if let Some(c) = s.highlight {
        style.push(format!("background-color:{}", c.hex()));
    }
    if let Some(f) = &s.family {
        style.push(format!("font-family:{}", css_string(f)));
    }
    let class = s.size.class();
    if !style.is_empty() || class.is_some() {
        out.push_str("<span");
        if let Some(c) = class {
            let _ = write!(out, " class=\"{c}\"");
        }
        if !style.is_empty() {
            out.push_str(" style=\"");
            escape(out, &style.join(";"), true);
            out.push('"');
        }
        out.push('>');
        closes.push("span");
    }
    closes
}

fn write_inline(out: &mut String, text: &str, base: usize, runs: &[(Range<usize>, CharStyle)]) {
    let end = base + text.len();
    let mut at = base;
    let piece = |out: &mut String, a: usize, b: usize| {
        escape(out, text.get(a - base..b - base).unwrap_or_default(), false);
    };
    for (r, s) in runs.iter().filter(|(r, _)| r.end > base && r.start < end) {
        let (a, b) = (r.start.max(base), r.end.min(end));
        if a > at {
            piece(out, at, a);
        }
        let closes = open_tags(out, s);
        piece(out, a, b);
        for t in closes.iter().rev() {
            let _ = write!(out, "</{t}>");
        }
        at = b;
    }
    if at < end {
        piece(out, at, end);
    }
}

fn list_tag(l: ListKind) -> Option<&'static str> {
    match l {
        ListKind::None => None,
        ListKind::Bullet => Some("<ul>"),
        ListKind::Number => Some("<ol>"),
        ListKind::Check { .. } => Some("<ul class=\"check\">"),
    }
}

pub fn to_html(doc: &RichDocument) -> String {
    let t = &doc.body;
    let mut out = String::with_capacity(t.text.len() * 2 + 512);
    out.push_str("<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n");
    let _ = writeln!(out, "<meta name=\"generator\" content=\"{GENERATOR}\">");
    for (n, v) in &doc.meta {
        out.push_str("<meta name=\"");
        escape(&mut out, n, true);
        out.push_str("\" content=\"");
        escape(&mut out, v, true);
        out.push_str("\">\n");
    }
    out.push_str("<title>");
    escape(&mut out, &doc.title, false);
    out.push_str("</title>\n");
    let _ = writeln!(out, "<style>{STYLE}</style>\n</head>\n<body>");
    let mut open: Option<ListKind> = None;
    let mut base = 0;
    for (i, line) in t.text.split('\n').enumerate() {
        let p = t.paras.get(i).copied().unwrap_or_default();
        if open.is_some_and(|o| !o.same_list(p.list)) {
            out.push_str(if open == Some(ListKind::Number) {
                "</ol>\n"
            } else {
                "</ul>\n"
            });
            open = None;
        }
        if open.is_none()
            && let Some(tag) = list_tag(p.list)
        {
            out.push_str(tag);
            out.push('\n');
            open = Some(p.list);
        }
        let el = if open.is_some() { "li" } else { "p" };
        let _ = write!(out, "<{el}");
        if p.list == (ListKind::Check { done: true }) {
            out.push_str(" class=\"done\"");
        }
        match p.align {
            Align::Start => {}
            Align::Center => out.push_str(" style=\"text-align:center\""),
            Align::End => out.push_str(" style=\"text-align:right\""),
        }
        out.push('>');
        if line.is_empty() {
            out.push_str("<br>");
        } else {
            write_inline(&mut out, line, base, &t.runs);
        }
        let _ = writeln!(out, "</{el}>");
        base += line.len() + 1;
    }
    if let Some(o) = open {
        out.push_str(if o == ListKind::Number {
            "</ol>\n"
        } else {
            "</ul>\n"
        });
    }
    out.push_str("</body>\n</html>\n");
    out
}

struct Tag<'a> {
    name: &'a str,
    close: bool,
    attrs: Vec<(&'a str, String)>,
}

impl Tag<'_> {
    fn attr(&self, n: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| *k == n)
            .map(|(_, v)| v.as_str())
    }
}

fn unescape(s: &str, at: usize) -> Result<String, HtmlError> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(rest.get(..i).unwrap_or_default());
        let tail = rest.get(i..).unwrap_or_default();
        let semi = tail
            .find(';')
            .ok_or(HtmlError::BadValue { at, what: "entity" })?;
        let ent = tail.get(1..semi).unwrap_or_default();
        let c = match ent {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            e => e
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| e.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32)
                .filter(|c| !forbidden(*c))
                .ok_or(HtmlError::BadValue { at, what: "entity" })?,
        };
        out.push(c);
        rest = tail.get(semi + 1..).unwrap_or_default();
    }
    out.push_str(rest);
    Ok(out)
}

fn parse_tag(src: &str, at: usize) -> Result<(Tag<'_>, usize), HtmlError> {
    let bad = |what| HtmlError::BadValue { at, what };
    let end = src.find('>').ok_or(bad("tag"))?;
    let inner = src.get(1..end).ok_or(bad("tag"))?;
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    let (close, inner) = match inner.strip_prefix('/') {
        Some(i) => (true, i),
        None => (false, inner),
    };
    let name_end = inner
        .find(|c: char| c.is_ascii_whitespace())
        .unwrap_or(inner.len());
    let name = inner.get(..name_end).unwrap_or_default();
    let mut rest = inner.get(name_end..).unwrap_or_default().trim_start();
    let mut attrs = Vec::new();
    while !rest.is_empty() {
        let eq = rest.find('=').ok_or(bad("attribute"))?;
        let key = rest.get(..eq).unwrap_or_default().trim();
        let after = rest.get(eq + 1..).unwrap_or_default().trim_start();
        let body = after.strip_prefix('"').ok_or(bad("attribute"))?;
        let q = body.find('"').ok_or(bad("attribute"))?;
        attrs.push((key, unescape(body.get(..q).unwrap_or_default(), at)?));
        rest = body.get(q + 1..).unwrap_or_default().trim_start();
    }
    Ok((Tag { name, close, attrs }, end + 1))
}

fn declarations(s: &str, at: usize) -> Result<Vec<(String, String)>, HtmlError> {
    let bad = HtmlError::BadValue { at, what: "style" };
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        let mut key = String::new();
        for c in chars.by_ref() {
            if c == ':' {
                break;
            }
            key.push(c);
        }
        let key = key.trim().to_string();
        if key.is_empty() {
            return Ok(out);
        }
        let mut value = String::new();
        let mut quoted = false;
        while let Some(c) = chars.next() {
            match c {
                '\'' if !quoted && value.trim().is_empty() => {
                    quoted = true;
                    value.clear();
                    loop {
                        match chars.next().ok_or_else(|| bad.clone())? {
                            '\\' => value.push(chars.next().ok_or_else(|| bad.clone())?),
                            '\'' => break,
                            c => value.push(c),
                        }
                    }
                }
                ';' => break,
                c if quoted && !c.is_whitespace() => return Err(bad),
                c if !quoted => value.push(c),
                _ => {}
            }
        }
        let value = if quoted {
            value
        } else {
            value.trim().to_string()
        };
        out.push((key, value));
    }
}

fn apply_tag(t: &Tag<'_>, base: &CharStyle, at: usize) -> Result<CharStyle, HtmlError> {
    let mut s = base.clone();
    match t.name {
        "b" => s.bold = true,
        "i" => s.italic = true,
        "u" => s.underline = true,
        "s" => s.strike = true,
        "a" => s.link = Some(Rc::from(t.attr("href").unwrap_or_default())),
        "span" => {
            if let Some(c) = t.attr("class") {
                s.size = SizeStep::from_class(c).ok_or(HtmlError::BadValue {
                    at,
                    what: "size class",
                })?;
            }
            for (k, v) in declarations(t.attr("style").unwrap_or_default(), at)? {
                let colour =
                    || Rgba::parse(&v).map_err(|_| HtmlError::BadValue { at, what: "colour" });
                match k.as_str() {
                    "color" => s.color = Some(colour()?),
                    "background-color" => s.highlight = Some(colour()?),
                    "font-family" => s.family = Some(Rc::from(v.as_str())),
                    _ => {
                        return Err(HtmlError::BadValue {
                            at,
                            what: "style property",
                        });
                    }
                }
            }
        }
        other => {
            return Err(HtmlError::Unexpected {
                at,
                found: format!("<{other}>"),
            });
        }
    }
    Ok(s)
}

fn para_of(t: &Tag<'_>, list: Option<ListKind>, at: usize) -> Result<Para, HtmlError> {
    let align = match t.attr("style") {
        None => Align::Start,
        Some("text-align:center") => Align::Center,
        Some("text-align:right") => Align::End,
        Some(_) => {
            return Err(HtmlError::BadValue {
                at,
                what: "alignment",
            });
        }
    };
    let list = match list {
        Some(ListKind::Check { .. }) => ListKind::Check {
            done: t.attr("class") == Some("done"),
        },
        Some(l) => l,
        None => ListKind::None,
    };
    Ok(Para { align, list })
}

pub fn from_html(src: &str) -> Result<RichDocument, HtmlError> {
    let mut doc = RichDocument::default();
    let mut rich = false;
    let mut i = 0;
    let mut in_body = false;
    let mut in_title = false;
    let mut list: Option<ListKind> = None;
    let mut block: Option<&str> = None;
    let mut stack: Vec<(String, CharStyle)> = Vec::new();
    let mut body_done = false;
    let mut done = false;
    let body = &mut doc.body;
    while i < src.len() {
        let rest = src.get(i..).unwrap_or_default();
        if done {
            if !rest.trim().is_empty() {
                return Err(HtmlError::Unexpected {
                    at: i,
                    found: rest.chars().take(16).collect(),
                });
            }
            break;
        }
        if rest.starts_with("<!") {
            i += rest.find('>').ok_or(HtmlError::Unclosed("!DOCTYPE"))? + 1;
            continue;
        }
        if rest.starts_with('<') {
            let (tag, len) = parse_tag(rest, i)?;
            i += len;
            let unexpected = || HtmlError::Unexpected {
                at: i - len,
                found: rest.get(..len).unwrap_or_default().to_string(),
            };
            match (tag.name, tag.close, in_body, block) {
                ("html", true, false, None) if body_done => done = true,
                ("html" | "head", _, false, None) if !body_done => {}
                ("meta", false, false, None) => {
                    if let (Some(n), Some(v)) = (tag.attr("name"), tag.attr("content")) {
                        if n == "generator" {
                            rich = v == GENERATOR;
                        } else {
                            doc.meta.push((n.to_string(), v.to_string()));
                        }
                    }
                }
                ("title", close, false, None) => in_title = !close,
                ("style", false, false, None) => {
                    let end = src
                        .get(i..)
                        .and_then(|r| r.find("</style>"))
                        .ok_or(HtmlError::Unclosed("style"))?;
                    i += end + "</style>".len();
                }
                ("body", false, false, None) if !body_done => {
                    if !rich {
                        return Err(HtmlError::NotRich);
                    }
                    in_body = true;
                }
                ("body", true, true, None) if list.is_none() => {
                    in_body = false;
                    body_done = true;
                }
                ("ul" | "ol", false, true, None) if list.is_none() => {
                    list = Some(match (tag.name, tag.attr("class")) {
                        ("ol", None) => ListKind::Number,
                        ("ul", None) => ListKind::Bullet,
                        ("ul", Some("check")) => ListKind::Check { done: false },
                        _ => return Err(unexpected()),
                    });
                }
                ("ul" | "ol", true, true, None) if list.is_some() => list = None,
                ("p", false, true, None) if list.is_none() => {
                    if !body.paras.is_empty() {
                        body.text.push('\n');
                    }
                    body.paras.push(para_of(&tag, None, i)?);
                    block = Some("p");
                }
                ("li", false, true, None) if list.is_some() => {
                    if !body.paras.is_empty() {
                        body.text.push('\n');
                    }
                    body.paras.push(para_of(&tag, list, i)?);
                    block = Some("li");
                }
                (name, true, true, Some(b)) if name == b => {
                    if !stack.is_empty() {
                        return Err(HtmlError::Unclosed("span"));
                    }
                    block = None;
                }
                ("br", false, true, Some(_)) => {}
                (name, true, true, Some(_)) => match stack.pop() {
                    Some((open, _)) if open == name => {}
                    _ => return Err(unexpected()),
                },
                (_, false, true, Some(_)) => {
                    let base = stack.last().map(|(_, s)| s.clone()).unwrap_or_default();
                    let style = apply_tag(&tag, &base, i)?;
                    stack.push((tag.name.to_string(), style));
                }
                _ => return Err(unexpected()),
            }
            continue;
        }
        let end = rest.find('<').unwrap_or(rest.len());
        let raw = rest.get(..end).unwrap_or_default();
        let text = unescape(raw, i)?;
        if (in_title || block.is_some()) && raw.chars().any(forbidden) {
            return Err(HtmlError::BadValue {
                at: i,
                what: "control character",
            });
        }
        if in_title {
            doc.title.push_str(&text);
        } else if block.is_some() {
            let start = body.text.len();
            body.text.push_str(&text);
            if let Some((_, s)) = stack.last()
                && !s.is_plain()
            {
                match body.runs.last_mut() {
                    Some((r, p)) if r.end == start && p == s => r.end = body.text.len(),
                    _ => body.runs.push((start..body.text.len(), s.clone())),
                }
            }
        } else if !text.trim().is_empty() {
            return Err(HtmlError::Unexpected { at: i, found: text });
        }
        i += end;
    }
    if !rich {
        return Err(HtmlError::NotRich);
    }
    if !done {
        return Err(HtmlError::Unclosed("html"));
    }
    if body.paras.is_empty() {
        body.paras.push(Para::default());
    }
    Ok(doc)
}

const IMPORT_MAX: usize = 1 << 20;
const IMPORT_DEPTH: usize = 64;

fn import_entity(ent: &str) -> Option<char> {
    match ent {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        e => e
            .strip_prefix("#x")
            .or_else(|| e.strip_prefix("#X"))
            .and_then(|h| u32::from_str_radix(h, 16).ok())
            .or_else(|| e.strip_prefix('#').and_then(|d| d.parse().ok()))
            .and_then(char::from_u32)
            .filter(|c| !forbidden(*c)),
    }
}

fn import_text(out: &mut String, raw: &str) {
    let mut space = out.ends_with(' ') || out.ends_with('\n') || out.is_empty();
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        let mut len = c.len_utf8();
        let ch = if c == '&' {
            let ent = rest.get(1..).and_then(|r| {
                let semi = r.find(';').filter(|n| *n <= 10)?;
                Some((import_entity(r.get(..semi)?)?, semi + 2))
            });
            match ent {
                Some((ch, n)) => {
                    len = n;
                    ch
                }
                None => '&',
            }
        } else {
            c
        };
        if ch.is_whitespace() {
            if !space {
                out.push(' ');
                space = true;
            }
        } else if !forbidden(ch) {
            out.push(ch);
            space = false;
        }
        rest = rest.get(len..).unwrap_or_default();
    }
}

fn import_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!("{name}="))? + name.len() + 1;
    let v = tag.get(at..)?;
    let q = v.chars().next()?;
    if q == '"' || q == '\'' {
        let body = v.get(1..)?;
        body.get(..body.find(q)?)
    } else {
        v.get(
            ..v.find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(v.len()),
        )
    }
}

fn safe_link(href: &str) -> bool {
    let h = href.trim().to_ascii_lowercase();
    h.starts_with("http://") || h.starts_with("https://") || h.starts_with("mailto:")
}

struct Importer {
    t: RichText,
    stack: Vec<(String, CharStyle)>,
    list: Vec<ListKind>,
}

impl Importer {
    fn style(&self) -> CharStyle {
        self.stack
            .last()
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }

    fn block(&mut self, list: ListKind) {
        let trimmed = self.t.text.trim_end_matches(' ').len();
        self.t.text.truncate(trimmed);
        if let Some((r, _)) = self.t.runs.last_mut() {
            r.end = r.end.min(trimmed);
        }
        if !self.t.text.is_empty() && !self.t.text.ends_with('\n') {
            self.t.text.push('\n');
            self.t.paras.push(Para::default());
        }
        if let Some(p) = self.t.paras.last_mut() {
            p.list = list;
        }
    }

    fn text(&mut self, raw: &str) {
        let start = self.t.text.len();
        import_text(&mut self.t.text, raw);
        let style = self.style();
        if self.t.text.len() > start && !style.is_plain() {
            match self.t.runs.last_mut() {
                Some((r, p)) if r.end == start && *p == style => r.end = self.t.text.len(),
                _ => self.t.runs.push((start..self.t.text.len(), style)),
            }
        }
    }

    fn open(&mut self, name: &str, tag: &str) {
        if self.stack.len() >= IMPORT_DEPTH {
            return;
        }
        let mut s = self.style();
        match name {
            "b" | "strong" => s.bold = true,
            "i" | "em" => s.italic = true,
            "u" | "ins" => s.underline = true,
            "s" | "strike" | "del" => s.strike = true,
            "h1" => {
                s.bold = true;
                s.size = SizeStep::Huge;
            }
            "h2" => {
                s.bold = true;
                s.size = SizeStep::Larger;
            }
            "h3" | "h4" | "h5" | "h6" => {
                s.bold = true;
                s.size = SizeStep::Large;
            }
            "a" => {
                s.link = import_attr(tag, "href")
                    .filter(|h| safe_link(h))
                    .map(Rc::from);
            }
            "span" | "font" | "code" | "small" | "big" | "sup" | "sub" | "mark" | "label" => {}
            _ => return,
        }
        self.stack.push((name.to_string(), s));
    }

    fn close(&mut self, name: &str) {
        if let Some(k) = self.stack.iter().rposition(|(n, _)| n == name) {
            self.stack.truncate(k);
        }
    }
}

pub fn import_html(src: &str) -> RichText {
    let mut cut = src.len().min(IMPORT_MAX);
    while !src.is_char_boundary(cut) {
        cut -= 1;
    }
    let src = src.get(..cut).unwrap_or_default();
    let mut im = Importer {
        t: RichText {
            text: String::new(),
            runs: Vec::new(),
            paras: vec![Para::default()],
        },
        stack: Vec::new(),
        list: Vec::new(),
    };
    let mut rest = src;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            im.text(rest);
            break;
        };
        im.text(rest.get(..lt).unwrap_or_default());
        rest = rest.get(lt..).unwrap_or_default();
        if let Some(after) = rest.strip_prefix("<!--") {
            rest = after
                .find("-->")
                .and_then(|e| after.get(e + 3..))
                .unwrap_or_default();
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag = rest.get(1..gt).unwrap_or_default();
        rest = rest.get(gt + 1..).unwrap_or_default();
        let (close, body) = match tag.strip_prefix('/') {
            Some(b) => (true, b),
            None => (false, tag),
        };
        let name = body
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match (name.as_str(), close) {
            ("script" | "style" | "head" | "title" | "template" | "noscript", false) => {
                let end = format!("</{name}");
                let lower = rest.to_ascii_lowercase();
                rest = lower
                    .find(&end)
                    .and_then(|e| rest.get(e..))
                    .and_then(|r| r.find('>').and_then(|g| r.get(g + 1..)))
                    .unwrap_or_default();
            }
            ("br", _) => {
                im.block(im.list.last().copied().unwrap_or_default());
            }
            ("ul" | "ol", false) => {
                if im.list.len() < IMPORT_DEPTH {
                    im.list.push(if name == "ol" {
                        ListKind::Number
                    } else {
                        ListKind::Bullet
                    });
                }
            }
            ("ul" | "ol", true) => {
                im.list.pop();
                im.block(ListKind::None);
            }
            ("li", false) => im.block(im.list.last().copied().unwrap_or(ListKind::Bullet)),
            (
                "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr" | "blockquote" | "pre"
                | "section" | "article" | "header" | "footer",
                _,
            ) => {
                im.block(ListKind::None);
                if close {
                    im.close(&name);
                } else {
                    im.open(&name, tag);
                }
            }
            (n, false) => im.open(n, tag),
            (n, true) => im.close(n),
        }
    }
    let mut t = im.t;
    let trimmed = t.text.trim_end().len();
    t.text.truncate(trimmed);
    t.runs.retain_mut(|(r, _)| {
        r.end = r.end.min(trimmed);
        r.start < r.end
    });
    let lines = t.text.split('\n').count();
    t.paras.resize(lines, Para::default());
    t
}
