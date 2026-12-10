use data_encoding::BASE64;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::inner::InnerStream;

const MAX_DEPTH: usize = 128;

pub(crate) enum Kid {
    Text(Zeroizing<String>),
    Node(Node),
}

pub(crate) struct Node {
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) kids: Vec<Kid>,
    pub(crate) secret: Option<Zeroizing<Vec<u8>>>,
}

impl Node {
    pub(crate) fn new(name: &str) -> Node {
        Node {
            name: name.to_string(),
            attrs: Vec::new(),
            kids: Vec::new(),
            secret: None,
        }
    }

    pub(crate) fn with_text(name: &str, text: impl Into<String>) -> Node {
        let mut n = Node::new(name);
        n.kids.push(Kid::Text(Zeroizing::new(text.into())));
        n
    }

    pub(crate) fn push(&mut self, child: Node) {
        self.kids.push(Kid::Node(child));
    }

    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn set_attr(&mut self, name: &str, value: &str) {
        self.attrs.push((name.to_string(), value.to_string()));
    }

    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for k in &self.kids {
            if let Kid::Text(t) = k {
                out.push_str(t);
            }
        }
        out
    }

    pub(crate) fn elements(&self) -> impl Iterator<Item = &Node> {
        self.kids.iter().filter_map(|k| match k {
            Kid::Node(n) => Some(n),
            Kid::Text(_) => None,
        })
    }

    pub(crate) fn first(&self, name: &str) -> Option<&Node> {
        self.elements().find(|n| n.name == name)
    }

    pub(crate) fn child_text(&self, name: &str) -> Option<String> {
        self.first(name).map(Node::text)
    }

    pub(crate) fn is_protected(&self) -> bool {
        self.attr("Protected")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    }

    pub(crate) fn secret_bytes(&self) -> Option<&[u8]> {
        self.secret.as_ref().map(|s| s.as_slice())
    }

    pub(crate) fn apply_stream(&mut self, stream: &mut InnerStream) -> Result<()> {
        if self.is_protected() {
            let mut bytes = match self.secret.take() {
                Some(s) => s,
                None => Zeroizing::new(
                    BASE64
                        .decode(self.text().trim().as_bytes())
                        .map_err(|_| Error::Corrupt("protected value encoding"))?,
                ),
            };
            stream.apply(bytes.as_mut_slice())?;
            self.secret = Some(bytes);
            self.kids.clear();
            return Ok(());
        }
        for k in &mut self.kids {
            if let Kid::Node(n) = k {
                n.apply_stream(stream)?;
            }
        }
        Ok(())
    }
}

fn start_node(e: &BytesStart<'_>) -> Result<Node> {
    let mut node = Node::new(&String::from_utf8_lossy(e.name().as_ref()));
    for a in e.attributes() {
        let a = a.map_err(|e| Error::Xml(e.to_string()))?;
        let value = a
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| Error::Xml(e.to_string()))?
            .into_owned();
        node.attrs
            .push((String::from_utf8_lossy(a.key.as_ref()).into_owned(), value));
    }
    Ok(node)
}

fn append_text(node: &mut Node, text: &str) {
    if let Some(Kid::Text(t)) = node.kids.last_mut() {
        if t.capacity() - t.len() < text.len() {
            let mut grown = Zeroizing::new(String::with_capacity((t.len() + text.len()) * 2));
            grown.push_str(t);
            std::mem::swap(t, &mut grown);
        }
        t.push_str(text);
    } else {
        node.kids.push(Kid::Text(Zeroizing::new(text.to_string())));
    }
}

fn entity(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Node> {
    let xml = |e: quick_xml::Error| Error::Xml(e.to_string());
    let mut reader = Reader::from_reader(bytes);
    let mut stack: Vec<Node> = vec![Node::new("")];
    loop {
        let event = reader.read_event().map_err(xml)?;
        match event {
            Event::Start(e) => {
                if stack.len() > MAX_DEPTH {
                    return Err(Error::Corrupt("xml nesting too deep"));
                }
                stack.push(start_node(&e)?);
            }
            Event::End(_) => {
                let done = stack.pop().ok_or(Error::Corrupt("unbalanced xml"))?;
                stack
                    .last_mut()
                    .ok_or(Error::Corrupt("unbalanced xml"))?
                    .push(done);
            }
            Event::Empty(e) => {
                let n = start_node(&e)?;
                stack
                    .last_mut()
                    .ok_or(Error::Corrupt("unbalanced xml"))?
                    .push(n);
            }
            Event::Text(t) => {
                let s = t.xml10_content().map_err(|e| Error::Xml(e.to_string()))?;
                if stack.len() > 1
                    && let Some(top) = stack.last_mut()
                {
                    append_text(top, &s);
                }
            }
            Event::CData(t) => {
                let s = t.decode().map_err(|e| Error::Xml(e.to_string()))?;
                if let Some(top) = stack.last_mut() {
                    append_text(top, &s);
                }
            }
            Event::GeneralRef(r) => {
                let c = match r.resolve_char_ref().map_err(xml)? {
                    Some(c) => c,
                    None => {
                        let name = r.decode().map_err(|e| Error::Xml(e.to_string()))?;
                        entity(&name).ok_or_else(|| Error::Xml(format!("entity &{name};")))?
                    }
                };
                if let Some(top) = stack.last_mut() {
                    append_text(top, c.encode_utf8(&mut [0u8; 4]));
                }
            }
            Event::Eof => break,
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    if stack.len() != 1 {
        return Err(Error::Corrupt("unbalanced xml"));
    }
    let mut root = stack.pop().ok_or(Error::Corrupt("unbalanced xml"))?;
    match (root.kids.pop(), root.kids.is_empty()) {
        (Some(Kid::Node(n)), true) => Ok(n),
        _ => Err(Error::Corrupt("xml needs exactly one root element")),
    }
}

fn escape(out: &mut Vec<u8>, text: &str, attr: bool) {
    for c in text.chars() {
        match c {
            '&' => out.extend_from_slice(b"&amp;"),
            '<' => out.extend_from_slice(b"&lt;"),
            '>' => out.extend_from_slice(b"&gt;"),
            '"' if attr => out.extend_from_slice(b"&quot;"),
            '\t' if attr => out.extend_from_slice(b"&#9;"),
            '\n' if attr => out.extend_from_slice(b"&#10;"),
            '\r' => out.extend_from_slice(b"&#13;"),
            '\t' | '\n' => out.push(c as u8),
            c if (c as u32) < 0x20 || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
}

pub(crate) fn serialize_into(node: &Node, out: &mut Vec<u8>) {
    out.push(b'<');
    out.extend_from_slice(node.name.as_bytes());
    for (k, v) in &node.attrs {
        out.push(b' ');
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(b"=\"");
        escape(out, v, true);
        out.push(b'"');
    }
    let secret = node.secret.as_ref();
    if node.kids.is_empty() && secret.is_none_or(|s| s.is_empty()) {
        out.extend_from_slice(b"/>");
        return;
    }
    out.push(b'>');
    if let Some(s) = secret {
        if node.is_protected() {
            out.extend_from_slice(BASE64.encode(s).as_bytes());
        } else {
            escape(out, &String::from_utf8_lossy(s), false);
        }
    } else {
        for k in &node.kids {
            match k {
                Kid::Text(t) => escape(out, t, false),
                Kid::Node(n) => serialize_into(n, out),
            }
        }
    }
    out.extend_from_slice(b"</");
    out.extend_from_slice(node.name.as_bytes());
    out.push(b'>');
}

pub(crate) fn serialize(node: &Node) -> Vec<u8> {
    let mut out = Vec::new();
    serialize_into(node, &mut out);
    out
}
