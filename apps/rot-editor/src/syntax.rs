use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use rot_ui::ropey::Rope;
use rot_ui::{Highlighter, SynRole};
use syntect::parsing::{
    ParseState, Scope, ScopeStack, ScopeStackOp, SyntaxDefinition, SyntaxSet, SyntaxSetBuilder,
};

pub const PLAIN: &str = "Plain text";

const CHECKPOINT_EVERY: usize = 64;
const MAX_CATCHUP: usize = 4000;
const MAX_LINE_BYTES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Type,
    Module,
    Section,
}

impl SymbolKind {
    pub fn label(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Type => "type",
            SymbolKind::Module => "module",
            SymbolKind::Section => "section",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub line: usize,
    pub name: String,
    pub kind: SymbolKind,
}

const NOOP: ScopeStackOp = ScopeStackOp::Noop;

static SYMBOL_SCOPES: LazyLock<Vec<(Scope, SymbolKind)>> = LazyLock::new(|| {
    [
        ("entity.name.function", SymbolKind::Function),
        ("entity.name.class", SymbolKind::Type),
        ("entity.name.struct", SymbolKind::Type),
        ("entity.name.enum", SymbolKind::Type),
        ("entity.name.trait", SymbolKind::Type),
        ("entity.name.type", SymbolKind::Type),
        ("entity.name.interface", SymbolKind::Type),
        ("entity.name.impl", SymbolKind::Type),
        ("entity.name.namespace", SymbolKind::Module),
        ("entity.name.module", SymbolKind::Module),
        ("entity.name.section", SymbolKind::Section),
    ]
    .into_iter()
    .filter_map(|(s, k)| Scope::new(s).ok().map(|s| (s, k)))
    .collect()
});

fn kind_of(stack: &[Scope]) -> Option<SymbolKind> {
    stack.iter().rev().find_map(|s| {
        SYMBOL_SCOPES
            .iter()
            .find(|(p, _)| p.is_prefix_of(*s))
            .map(|(_, k)| *k)
    })
}

const TOML_SYNTAX: &str = include_str!("../data/TOML.sublime-syntax");

pub struct Sets {
    base: SyntaxSet,
    extra: SyntaxSet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    Base,
    Extra,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Syntax {
    which: Which,
    index: usize,
    pub name: String,
}

static SETS: LazyLock<Arc<Sets>> = LazyLock::new(|| {
    let mut b = SyntaxSetBuilder::new();
    if let Ok(def) = SyntaxDefinition::load_from_str(TOML_SYNTAX, true, Some("TOML")) {
        b.add(def);
    }
    Arc::new(Sets {
        base: SyntaxSet::load_defaults_newlines(),
        extra: b.build(),
    })
});

pub fn sets() -> Arc<Sets> {
    Arc::clone(&SETS)
}

impl Sets {
    fn set(&self, w: Which) -> &SyntaxSet {
        match w {
            Which::Base => &self.base,
            Which::Extra => &self.extra,
        }
    }

    fn make(&self, w: Which, index: usize) -> Option<Syntax> {
        let s = self.set(w).syntaxes().get(index)?;
        Some(Syntax {
            which: w,
            index,
            name: s.name.clone(),
        })
    }

    fn by_extension(&self, ext: &str) -> Option<Syntax> {
        for w in [Which::Extra, Which::Base] {
            let set = self.set(w);
            if let Some(s) = set.find_syntax_by_extension(ext) {
                let index = set.syntaxes().iter().position(|x| x.name == s.name)?;
                return self.make(w, index);
            }
        }
        None
    }

    fn by_first_line(&self, line: &str) -> Option<Syntax> {
        for w in [Which::Extra, Which::Base] {
            let set = self.set(w);
            if let Some(s) = set.find_syntax_by_first_line(line) {
                let index = set.syntaxes().iter().position(|x| x.name == s.name)?;
                return self.make(w, index);
            }
        }
        None
    }

    pub fn by_name(&self, name: &str) -> Option<Syntax> {
        for w in [Which::Extra, Which::Base] {
            if let Some(i) = self
                .set(w)
                .syntaxes()
                .iter()
                .position(|x| x.name.eq_ignore_ascii_case(name))
            {
                return self.make(w, i);
            }
        }
        None
    }

    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = [&self.extra, &self.base]
            .iter()
            .flat_map(|s| s.syntaxes().iter())
            .filter(|s| !s.hidden)
            .map(|s| s.name.clone())
            .collect();
        v.sort_by_key(|n| n.to_lowercase());
        v.dedup();
        v
    }

    pub fn detect(&self, path: Option<&Path>, first_line: &str) -> Option<Syntax> {
        if let Some(p) = path {
            let name = p.file_name().and_then(|n| n.to_str());
            let ext = p.extension().and_then(|n| n.to_str());
            if let Some(s) = name
                .and_then(|n| self.by_extension(n))
                .or_else(|| ext.and_then(|e| self.by_extension(e)))
            {
                return Some(s);
            }
        }
        self.by_first_line(first_line)
    }

    pub fn symbols(&self, syntax: &Syntax, text: &str) -> Vec<Symbol> {
        let set = self.set(syntax.which);
        let Some(def) = set.syntaxes().get(syntax.index) else {
            return Vec::new();
        };
        let mut state = ParseState::new(def);
        let mut stack = ScopeStack::new();
        let mut found = Vec::new();
        for (i, line) in text.split_inclusive('\n').enumerate() {
            if line.len() > MAX_LINE_BYTES {
                continue;
            }
            let Ok(ops) = state.parse_line(line, set) else {
                break;
            };
            let mut name = String::new();
            let mut kind = None;
            let mut at = 0;
            for (pos, op) in ops
                .iter()
                .map(|(p, o)| (*p, o))
                .chain([(line.len(), &NOOP)])
            {
                if let Some(k) = kind_of(stack.as_slice())
                    && let Some(part) = line.get(at..pos)
                {
                    kind = Some(k);
                    name.push_str(part);
                }
                at = pos;
                if stack.apply(op).is_err() {
                    break;
                }
            }
            let name = name.trim();
            if let Some(kind) = kind
                && !name.is_empty()
            {
                found.push(Symbol {
                    line: i + 1,
                    name: name.to_string(),
                    kind,
                });
            }
        }
        found
    }

    pub fn highlighter(self: &Arc<Sets>, syntax: &Syntax) -> Option<Box<dyn Highlighter>> {
        let state = self.set(syntax.which).syntaxes().get(syntax.index)?;
        Some(Box::new(Highlight {
            sets: Arc::clone(self),
            which: syntax.which,
            fresh: ParseState::new(state),
            checkpoints: BTreeMap::new(),
            cursor: None,
        }))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Comment {
    pub line: Option<&'static str>,
    pub block: Option<(&'static str, &'static str)>,
}

pub fn comment_tokens(name: &str) -> Comment {
    let n = name.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| n.contains(k));
    let is = |keys: &[&str]| keys.iter().any(|k| n == *k);
    let line = |t: &'static str| Comment {
        line: Some(t),
        block: None,
    };
    let c_block = Some(("/*", "*/"));
    if has(&[
        "rust",
        "c++",
        "c#",
        "java",
        "scala",
        "groovy",
        "objective",
        "swift",
        "kotlin",
        "php",
        "typescript",
        "json",
    ]) || is(&["c", "go", "d"])
    {
        return Comment {
            line: Some("//"),
            block: c_block,
        };
    }
    if has(&["css", "less", "sass", "scss"]) {
        return Comment {
            line: None,
            block: c_block,
        };
    }
    if has(&["html", "xml", "markdown", "svg"]) {
        return Comment {
            line: None,
            block: Some(("<!--", "-->")),
        };
    }
    if has(&["haskell", "lua", "sql", "ada", "vhdl", "elm"]) {
        return line("--");
    }
    if has(&["lisp", "clojure", "scheme", "ini", "asm"]) {
        return line(";");
    }
    if has(&["erlang", "latex", "tex", "matlab", "octave", "prolog"]) {
        return line("%");
    }
    if has(&["batch"]) {
        return line("::");
    }
    if has(&["vim"]) {
        return line("\"");
    }
    if has(&[
        "python",
        "ruby",
        "perl",
        "shell",
        "bash",
        "make",
        "yaml",
        "toml",
        "tcl",
        "cmake",
        "docker",
        "properties",
        "diff",
        "nim",
        "julia",
        "powershell",
        "awk",
        "rails",
        "crystal",
        "elixir",
        "coffee",
        "conf",
    ]) || is(&["r"])
    {
        return line("#");
    }
    if n.contains("javascript") {
        return Comment {
            line: Some("//"),
            block: c_block,
        };
    }
    Comment::default()
}

static ROLES: LazyLock<Vec<(Scope, SynRole)>> = LazyLock::new(|| {
    [
        ("comment", SynRole::Comment),
        ("string", SynRole::String),
        ("constant.numeric", SynRole::Number),
        ("constant.character.escape", SynRole::Escape),
        ("constant", SynRole::Constant),
        ("invalid", SynRole::Error),
        ("keyword.operator", SynRole::Operator),
        ("keyword", SynRole::Keyword),
        ("storage.type", SynRole::Type),
        ("storage", SynRole::Keyword),
        ("entity.name.function", SynRole::Function),
        ("entity.name.tag", SynRole::Tag),
        ("entity.name.section", SynRole::Function),
        ("entity.name", SynRole::Type),
        ("entity.other.attribute-name", SynRole::Attribute),
        ("entity.other.inherited-class", SynRole::Type),
        ("support.function", SynRole::Function),
        ("support.type", SynRole::Type),
        ("support.class", SynRole::Type),
        ("support.constant", SynRole::Constant),
        ("meta.function-call", SynRole::Function),
        ("variable.function", SynRole::Function),
        ("variable.parameter", SynRole::Variable),
        ("variable", SynRole::Variable),
        ("markup.heading", SynRole::Keyword),
        ("markup.inserted", SynRole::String),
        ("markup.deleted", SynRole::Error),
        ("markup.raw", SynRole::String),
        ("markup.bold", SynRole::Keyword),
        ("markup.underline.link", SynRole::Attribute),
        ("punctuation", SynRole::Punctuation),
    ]
    .into_iter()
    .filter_map(|(s, r)| Scope::new(s).ok().map(|s| (s, r)))
    .collect()
});

fn role_of(stack: &[Scope]) -> SynRole {
    let mut punct = false;
    for s in stack.iter().rev() {
        for (p, r) in ROLES.iter() {
            if p.is_prefix_of(*s) {
                if *r == SynRole::Punctuation {
                    punct = true;
                } else {
                    return *r;
                }
                break;
            }
        }
    }
    if punct {
        SynRole::Punctuation
    } else {
        SynRole::Plain
    }
}

struct Highlight {
    sets: Arc<Sets>,
    which: Which,
    fresh: ParseState,
    checkpoints: BTreeMap<usize, (ParseState, ScopeStack)>,
    cursor: Option<(usize, ParseState, ScopeStack)>,
}

impl Highlight {
    fn line_text(rope: &Rope, line: usize) -> Option<String> {
        let s = rope.get_line(line)?;
        let mut t = s.to_string();
        if !t.ends_with('\n') {
            t.push('\n');
        }
        Some(t)
    }

    fn start(&self, line: usize) -> (usize, ParseState, ScopeStack) {
        let ck = self
            .checkpoints
            .range(..=line)
            .next_back()
            .map(|(l, (p, s))| (*l, p.clone(), s.clone()));
        let cur = self
            .cursor
            .as_ref()
            .filter(|(l, _, _)| *l <= line)
            .map(|(l, p, s)| (*l, p.clone(), s.clone()));
        let best = match (ck, cur) {
            (Some(a), Some(b)) => Some(if b.0 >= a.0 { b } else { a }),
            (a, b) => a.or(b),
        };
        match best {
            Some(b) if line - b.0 <= MAX_CATCHUP => b,
            _ if line <= MAX_CATCHUP => (0, self.fresh.clone(), ScopeStack::new()),
            _ => {
                let at = line - line % CHECKPOINT_EVERY;
                (at, self.fresh.clone(), ScopeStack::new())
            }
        }
    }
}

impl Highlighter for Highlight {
    fn edited(&mut self, first_line: usize) {
        self.checkpoints.retain(|l, _| *l <= first_line);
        if self
            .cursor
            .as_ref()
            .is_some_and(|(l, _, _)| *l > first_line)
        {
            self.cursor = None;
        }
    }

    fn spans(&mut self, rope: &Rope, line: usize) -> Vec<(Range<usize>, SynRole)> {
        let sets = Arc::clone(&self.sets);
        let set = sets.set(self.which);
        let (mut at, mut state, mut stack) = self.start(line);
        while at < line {
            let Some(text) = Highlight::line_text(rope, at) else {
                return Vec::new();
            };
            if at.is_multiple_of(CHECKPOINT_EVERY) {
                self.checkpoints
                    .entry(at)
                    .or_insert_with(|| (state.clone(), stack.clone()));
            }
            if text.len() <= MAX_LINE_BYTES {
                match state.parse_line(&text, set) {
                    Ok(ops) => {
                        for (_, op) in &ops {
                            let _ = stack.apply(op);
                        }
                    }
                    Err(_) => {
                        state = self.fresh.clone();
                        stack = ScopeStack::new();
                    }
                }
            }
            at += 1;
        }
        if line.is_multiple_of(CHECKPOINT_EVERY) {
            self.checkpoints
                .entry(line)
                .or_insert_with(|| (state.clone(), stack.clone()));
        }
        let Some(text) = Highlight::line_text(rope, line) else {
            return Vec::new();
        };
        if text.len() > MAX_LINE_BYTES {
            return Vec::new();
        }
        let Ok(ops) = state.parse_line(&text, set) else {
            return Vec::new();
        };
        let body = text.len() - 1;
        let mut out: Vec<(Range<usize>, SynRole)> = Vec::new();
        let mut last = 0usize;
        let push =
            |from: usize, to: usize, role: SynRole, out: &mut Vec<(Range<usize>, SynRole)>| {
                let to = to.min(body);
                if to > from && role != SynRole::Plain {
                    match out.last_mut() {
                        Some((r, k)) if *k == role && r.end == from => r.end = to,
                        _ => out.push((from..to, role)),
                    }
                }
            };
        for (pos, op) in &ops {
            push(last, *pos, role_of(stack.as_slice()), &mut out);
            last = *pos;
            let _ = stack.apply(op);
        }
        push(last, body, role_of(stack.as_slice()), &mut out);
        self.cursor = Some((line + 1, state, stack));
        out
    }
}
