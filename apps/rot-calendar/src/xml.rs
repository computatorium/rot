#[derive(Clone, Debug, Default)]
pub struct Node {
    pub name: String,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }

    pub fn find(&self, name: &str) -> Option<&Node> {
        for c in &self.children {
            if c.name == name {
                return Some(c);
            }
            if let Some(n) = c.find(name) {
                return Some(n);
            }
        }
        None
    }

    pub fn value(&self) -> &str {
        self.text.trim()
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(rest.get(..at).unwrap_or(""));
        let tail = rest.get(at + 1..).unwrap_or("");
        let Some((entity, after)) = tail.split_once(';').filter(|(e, _)| e.len() <= 8) else {
            out.push('&');
            rest = tail;
            continue;
        };
        let ch = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn local_name(tag: &str) -> Option<String> {
    let raw = tag.trim_end_matches('/').split_whitespace().next()?;
    Some(raw.rsplit(':').next()?.to_ascii_lowercase())
}

const MAX_DEPTH: usize = 64;

pub fn parse(src: &str) -> Option<Node> {
    let mut stack: Vec<Node> = vec![Node::default()];
    let mut rest = src;
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            stack.last_mut()?.text.push_str(&unescape(rest));
            break;
        };
        stack.last_mut()?.text.push_str(&unescape(rest.get(..at)?));
        rest = rest.get(at..)?;
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.split_once("-->")?.1;
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let (text, after) = r.split_once("]]>")?;
            stack.last_mut()?.text.push_str(text);
            rest = after;
        } else if rest.starts_with("<?") || rest.starts_with("<!") {
            rest = rest.split_once('>')?.1;
        } else if let Some(r) = rest.strip_prefix("</") {
            let after = r.split_once('>')?.1;
            let done = stack.pop()?;
            stack.last_mut()?.children.push(done);
            rest = after;
        } else {
            let (tag, after) = rest.get(1..)?.split_once('>')?;
            let node = Node {
                name: local_name(tag)?,
                ..Node::default()
            };
            if tag.ends_with('/') {
                stack.last_mut()?.children.push(node);
            } else {
                if stack.len() > MAX_DEPTH {
                    return None;
                }
                stack.push(node);
            }
            rest = after;
        }
    }
    if stack.len() != 1 {
        return None;
    }
    stack.pop()?.children.into_iter().next()
}
