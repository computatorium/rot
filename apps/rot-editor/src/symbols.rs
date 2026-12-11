const KEYWORDS: [&str; 13] = [
    "fn",
    "struct",
    "enum",
    "trait",
    "impl",
    "mod",
    "def",
    "class",
    "function",
    "func",
    "interface",
    "type",
    "namespace",
];

const MODIFIERS: [&str; 15] = [
    "pub",
    "async",
    "export",
    "default",
    "static",
    "public",
    "private",
    "protected",
    "final",
    "abstract",
    "unsafe",
    "extern",
    "const",
    "override",
    "inline",
];

const NAME_END: [char; 8] = ['(', '<', '{', ':', ';', '=', '[', ','];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub line: usize,
    pub label: String,
}

pub fn scan(text: &str) -> Vec<Symbol> {
    text.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let mut words = line
                .split_whitespace()
                .skip_while(|w| MODIFIERS.contains(w) || w.starts_with("pub("));
            let keyword = words.next().filter(|w| KEYWORDS.contains(w))?;
            let name = words
                .next()?
                .split(NAME_END)
                .next()
                .filter(|n| !n.is_empty())?;
            let depth = line.len() - line.trim_start().len();
            let indent = " ".repeat(depth.min(8));
            Some(Symbol {
                line: i + 1,
                label: format!("{indent}{keyword} {name}  \u{b7}  {}", i + 1),
            })
        })
        .collect()
}
