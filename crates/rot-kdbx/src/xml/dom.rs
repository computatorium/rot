use std::borrow::Cow;

use data_encoding::BASE64;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use rot_sys::secret::Grow;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::inner::InnerStream;
use crate::limits::{PAYLOAD_MAX_BYTES, XML_MAX_DEPTH, XML_MAX_NODES, admit};

const WHAT: &str = "the vault XML";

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

    fn texts(&self) -> impl Iterator<Item = &str> {
        self.kids.iter().filter_map(|k| match k {
            Kid::Text(t) => Some(t.as_str()),
            Kid::Node(_) => None,
        })
    }

    pub(crate) fn text(&self) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::with_capacity(self.texts().map(str::len).sum()));
        for t in self.texts() {
            out.push_str(t);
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

    pub(crate) fn child_text(&self, name: &str) -> Option<Zeroizing<String>> {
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
        t.reserve_wiped(text.len());
        t.push_str(text);
    } else {
        node.kids.push(Kid::Text(Zeroizing::new(text.to_string())));
    }
}

fn append_wiped(node: Option<&mut Node>, text: Cow<'_, str>) {
    if let Some(node) = node {
        append_text(node, &text);
    }
    if let Cow::Owned(owned) = text {
        drop(Zeroizing::new(owned));
    }
}

fn opened(nodes: &mut usize) -> Result<()> {
    *nodes += 1;
    if *nodes > XML_MAX_NODES {
        return Err(Error::TooLarge(WHAT));
    }
    Ok(())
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
    admit(bytes, PAYLOAD_MAX_BYTES, WHAT)?;
    let xml = |e: quick_xml::Error| Error::Xml(e.to_string());
    let mut reader = Reader::from_reader(bytes);
    let mut stack: Vec<Node> = vec![Node::new("")];
    let mut nodes = 0usize;
    loop {
        let event = reader.read_event().map_err(xml)?;
        match event {
            Event::Start(e) => {
                if stack.len() > XML_MAX_DEPTH {
                    return Err(Error::Corrupt("xml nesting too deep"));
                }
                opened(&mut nodes)?;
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
                opened(&mut nodes)?;
                let n = start_node(&e)?;
                stack
                    .last_mut()
                    .ok_or(Error::Corrupt("unbalanced xml"))?
                    .push(n);
            }
            Event::Text(t) => {
                let s = t.xml10_content().map_err(|e| Error::Xml(e.to_string()))?;
                let inside = stack.len() > 1;
                append_wiped(stack.last_mut().filter(|_| inside), s);
            }
            Event::CData(t) => {
                let s = t.decode().map_err(|e| Error::Xml(e.to_string()))?;
                append_wiped(stack.last_mut(), s);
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

type Out = Zeroizing<Vec<u8>>;

fn put(out: &mut Out, bytes: &[u8]) {
    out.reserve_wiped(bytes.len());
    out.extend_from_slice(bytes);
}

fn escape(out: &mut Out, text: &str, attr: bool) {
    for c in text.chars() {
        match c {
            '&' => put(out, b"&amp;"),
            '<' => put(out, b"&lt;"),
            '>' => put(out, b"&gt;"),
            '"' if attr => put(out, b"&quot;"),
            '\t' if attr => put(out, b"&#9;"),
            '\n' if attr => put(out, b"&#10;"),
            '\r' => put(out, b"&#13;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' => {}
            '\u{fffe}' | '\u{ffff}' => {}
            c => put(out, c.encode_utf8(&mut [0u8; 4]).as_bytes()),
        }
    }
}

fn escape_bytes(out: &mut Out, bytes: &[u8]) {
    for chunk in bytes.utf8_chunks() {
        escape(out, chunk.valid(), false);
        if !chunk.invalid().is_empty() {
            put(out, "\u{fffd}".as_bytes());
        }
    }
}

pub(crate) fn serialize_into(node: &Node, out: &mut Out) {
    put(out, b"<");
    put(out, node.name.as_bytes());
    for (k, v) in &node.attrs {
        put(out, b" ");
        put(out, k.as_bytes());
        put(out, b"=\"");
        escape(out, v, true);
        put(out, b"\"");
    }
    let secret = node.secret.as_ref();
    if node.kids.is_empty() && secret.is_none_or(|s| s.is_empty()) {
        put(out, b"/>");
        return;
    }
    put(out, b">");
    if let Some(s) = secret {
        if node.is_protected() {
            put(out, BASE64.encode(s).as_bytes());
        } else {
            escape_bytes(out, s);
        }
    } else {
        for k in &node.kids {
            match k {
                Kid::Text(t) => escape(out, t, false),
                Kid::Node(n) => serialize_into(n, out),
            }
        }
    }
    put(out, b"</");
    put(out, node.name.as_bytes());
    put(out, b">");
}

pub(crate) fn serialize(node: &Node) -> Out {
    let mut out = Zeroizing::new(Vec::new());
    serialize_into(node, &mut out);
    out
}
