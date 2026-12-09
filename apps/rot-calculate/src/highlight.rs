use std::ops::Range;

use rot_ui::ropey::Rope;
use rot_ui::{Highlighter, SynRole};

use rot_calculate::engine::FUNCTIONS;
use rot_calculate::syntax::{Tok, lex};

const WORDS: [&str; 6] = ["to", "mod", "and", "or", "xor", "not"];
const CONSTANTS: [&str; 8] = ["pi", "π", "e", "tau", "τ", "phi", "φ", "ans"];

pub struct Highlight;

impl Highlighter for Highlight {
    fn edited(&mut self, _first_line: usize) {}

    fn spans(&mut self, rope: &Rope, line: usize) -> Vec<(Range<usize>, SynRole)> {
        let Some(text) = rope.get_line(line).map(|l| l.to_string()) else {
            return Vec::new();
        };
        let Ok(lexed) = lex(&text) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (i, t) in lexed.tokens.iter().enumerate() {
            let next_open = lexed
                .tokens
                .get(i + 1)
                .is_some_and(|n| matches!(n.tok, Tok::Open));
            let role = match &t.tok {
                Tok::Num(_) | Tok::Int(_) => SynRole::Number,
                Tok::Id(n) if WORDS.contains(&n.as_str()) => SynRole::Keyword,
                Tok::Id(n) if FUNCTIONS.contains(&n.as_str()) || next_open => SynRole::Function,
                Tok::Id(n) if CONSTANTS.contains(&n.as_str()) => SynRole::Constant,
                Tok::Id(_) => SynRole::Variable,
                Tok::Op(_) => SynRole::Operator,
                Tok::Open | Tok::Close | Tok::Comma => SynRole::Punctuation,
            };
            out.push((t.at..t.end, role));
        }
        if let Some(c) = lexed.comment {
            out.push((c..text.trim_end_matches('\n').len(), SynRole::Comment));
        }
        out
    }
}
