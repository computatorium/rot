//! `com.canonical.dbusmenu` layouts as rot-ui menus. Pure: the D-Bus
//! values are first reduced to a [`Node`] tree, which is then converted
//! (`visible`, `enabled`, separators, check marks, radio groups, submenus,
//! mnemonics). The menu item's command is the dbusmenu item id in decimal,
//! which is what `Event("clicked")` needs.

use rot_ui::{ItemKind, Menu, MenuItem};
use zbus::zvariant::Value;

/// One layout node with the properties the menu needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub id: i32,
    pub label: String,
    pub separator: bool,
    pub visible: bool,
    pub enabled: bool,
    /// "checkmark", "radio" or empty.
    pub toggle: String,
    /// 1 checked, 0 unchecked, -1 indeterminate (shown unchecked).
    pub state: i32,
    pub submenu: bool,
    pub children: Vec<Node>,
}

fn strip_variant<'a, 'b>(mut v: &'b Value<'a>) -> &'b Value<'a> {
    while let Value::Value(inner) = v {
        v = inner;
    }
    v
}

fn as_int(v: &Value<'_>) -> Option<i32> {
    match strip_variant(v) {
        Value::I32(i) => Some(*i),
        Value::U32(i) => i32::try_from(*i).ok(),
        Value::I16(i) => Some(i32::from(*i)),
        Value::U16(i) => Some(i32::from(*i)),
        Value::U8(i) => Some(i32::from(*i)),
        Value::I64(i) => i32::try_from(*i).ok(),
        Value::Bool(b) => Some(i32::from(*b)),
        _ => None,
    }
}

impl Node {
    /// Apply one dbusmenu property.
    fn set(&mut self, key: &str, val: &Value<'_>) {
        match (key, strip_variant(val)) {
            ("label", Value::Str(s)) => self.label = s.to_string(),
            ("type", Value::Str(s)) => self.separator = s.as_str() == "separator",
            ("visible", v) => self.visible = as_int(v) != Some(0),
            ("enabled", v) => self.enabled = as_int(v) != Some(0),
            ("toggle-type", Value::Str(s)) => self.toggle = s.to_string(),
            ("toggle-state", v) => self.state = as_int(v).unwrap_or(0),
            ("children-display", Value::Str(s)) => self.submenu = s.as_str() == "submenu",
            _ => {}
        }
    }
}

/// The reply of `GetLayout` after the revision: `(ia{sv}av)`.
#[derive(Debug, serde::Deserialize, zbus::zvariant::Type)]
pub struct Layout {
    pub id: i32,
    pub props: std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    pub children: Vec<zbus::zvariant::OwnedValue>,
}

impl Layout {
    pub fn into_node(self) -> Node {
        let mut n = Node {
            id: self.id,
            visible: true,
            enabled: true,
            ..Node::default()
        };
        for (k, v) in &self.props {
            n.set(k, v);
        }
        n.children = self
            .children
            .iter()
            .filter_map(|c| parse_value(c))
            .collect();
        n
    }
}

/// The D-Bus layout struct `(ia{sv}av)` (possibly inside a variant) as a
/// node tree; `None` when it is not one.
pub fn parse_value(v: &Value<'_>) -> Option<Node> {
    let Value::Structure(s) = strip_variant(v) else {
        return None;
    };
    let f = s.fields();
    let id = as_int(f.first()?)?;
    let mut n = Node {
        id,
        visible: true,
        enabled: true,
        ..Node::default()
    };
    if let Value::Dict(d) = strip_variant(f.get(1)?) {
        for (k, val) in d.iter() {
            let Value::Str(k) = strip_variant(k) else {
                continue;
            };
            n.set(k.as_str(), val);
        }
    }
    if let Value::Array(a) = strip_variant(f.get(2)?) {
        n.children = a.iter().filter_map(parse_value).collect();
    }
    Some(n)
}

/// dbusmenu labels mark the mnemonic with `_` (`__` is a literal one);
/// rot-ui uses `&` (`&&` literal).
pub fn label(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    let mut marked = false;
    while let Some(c) = it.next() {
        match c {
            '&' => out.push_str("&&"),
            '_' if it.peek() == Some(&'_') => {
                it.next();
                out.push('_');
            }
            '_' if !marked => {
                marked = true;
                out.push('&');
            }
            '_' => {}
            c => out.push(c),
        }
    }
    out
}

fn items(children: &[Node]) -> Vec<MenuItem> {
    let mut out: Vec<MenuItem> = Vec::new();
    for c in children.iter().filter(|c| c.visible) {
        let item = if c.separator {
            // No leading or doubled separators.
            if out.last().is_none_or(|l| l.kind == ItemKind::Separator) {
                continue;
            }
            MenuItem::separator()
        } else if c.submenu || !c.children.is_empty() {
            let mut it = MenuItem::submenu(label(&c.label), Menu::new(items(&c.children)));
            it.command = c.id.to_string();
            it
        } else {
            let it = MenuItem::new(label(&c.label), c.id.to_string());
            match c.toggle.as_str() {
                "checkmark" => it.checkable(c.state == 1),
                "radio" => it.radio(0, c.state == 1),
                _ => it,
            }
        };
        out.push(if c.enabled { item } else { item.disabled() });
    }
    while out.last().is_some_and(|l| l.kind == ItemKind::Separator) {
        out.pop();
    }
    out
}

/// The menu shown for a layout root; `None` when nothing is visible.
pub fn to_menu(root: &Node) -> Option<Menu> {
    let it = items(&root.children);
    (!it.is_empty()).then(|| Menu::new(it))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zbus::zvariant::StructureBuilder;

    use super::*;

    fn n(id: i32, label: &str) -> Node {
        Node {
            id,
            label: label.into(),
            visible: true,
            enabled: true,
            ..Node::default()
        }
    }

    fn fixture() -> Node {
        let mut root = n(0, "");
        let mut sep = n(2, "");
        sep.separator = true;
        let mut hidden = n(3, "Hidden");
        hidden.visible = false;
        let mut off = n(4, "_Disabled");
        off.enabled = false;
        let mut chk = n(5, "Check");
        chk.toggle = "checkmark".into();
        chk.state = 1;
        let mut radio = n(6, "Radio");
        radio.toggle = "radio".into();
        let mut sub = n(7, "More");
        sub.submenu = true;
        sub.children = vec![n(8, "Inner")];
        let mut sep2 = sep.clone();
        sep2.id = 9;
        let mut sep3 = sep.clone();
        sep3.id = 10;
        root.children = vec![
            sep.clone(),
            n(1, "_Open & go"),
            sep,
            hidden,
            off,
            chk,
            radio,
            sub,
            sep2,
            sep3,
        ];
        root
    }

    #[test]
    fn layout_becomes_a_menu() {
        let m = to_menu(&fixture()).unwrap();
        let labels: Vec<_> = m.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            ["&Open && go", "", "&Disabled", "Check", "Radio", "More"],
            "leading, doubled and trailing separators and hidden items are dropped"
        );
        assert_eq!(m.items[0].command, "1");
        assert_eq!(m.items[1].kind, ItemKind::Separator);
        assert!(!m.items[2].enabled);
        assert_eq!(m.items[3].kind, ItemKind::Check);
        assert!(m.items[3].checked);
        assert_eq!(m.items[4].kind, ItemKind::Radio(0));
        assert!(!m.items[4].checked);
        let ItemKind::Submenu(sub) = &m.items[5].kind else {
            panic!("submenu")
        };
        assert_eq!(sub.items[0].command, "8");
    }

    #[test]
    fn empty_layouts_have_no_menu() {
        assert_eq!(to_menu(&n(0, "")), None);
        let mut r = n(0, "");
        let mut h = n(1, "x");
        h.visible = false;
        r.children = vec![h];
        assert_eq!(to_menu(&r), None);
    }

    #[test]
    fn mnemonic_markers_convert() {
        assert_eq!(label("_File"), "&File");
        assert_eq!(label("A__B"), "A_B");
        assert_eq!(label("Fish & _Chips"), "Fish && &Chips");
        assert_eq!(label("a_b_c"), "a&bc", "only the first marker counts");
    }

    #[test]
    fn d_bus_values_parse_into_nodes() {
        let props = |label: &str, extra: Option<(&str, Value<'static>)>| {
            let mut m: HashMap<String, Value<'static>> = HashMap::new();
            m.insert("label".into(), Value::new(label.to_string()));
            if let Some((k, v)) = extra {
                m.insert(k.into(), v);
            }
            Value::new(m)
        };
        let leaf = |id: i32, label: &str, extra| {
            Value::new(
                StructureBuilder::new()
                    .add_field(id)
                    .append_field(props(label, extra))
                    .append_field(Value::new(Vec::<Value<'static>>::new()))
                    .build()
                    .unwrap(),
            )
        };
        let root = StructureBuilder::new()
            .add_field(0i32)
            .append_field(props("", None))
            .append_field(Value::new(vec![
                Value::new(leaf(1, "One", None)),
                Value::new(leaf(2, "Two", Some(("enabled", Value::new(false))))),
                Value::new(leaf(
                    3,
                    "Three",
                    Some(("type", Value::new("separator".to_string()))),
                )),
            ]))
            .build()
            .unwrap();
        let node = parse_value(&Value::Structure(root)).unwrap();
        assert_eq!(node.children.len(), 3);
        assert_eq!(node.children[0].label, "One");
        assert!(node.children[0].enabled);
        assert!(!node.children[1].enabled);
        assert!(node.children[2].separator);
        let m = to_menu(&node).unwrap();
        assert_eq!(m.items.len(), 2, "trailing separator dropped");
    }
}
