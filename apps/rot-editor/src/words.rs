use std::collections::HashSet;

use rot_ui::ropey::Rope;

const MIN_LEN: usize = 3;
const BUDGET: usize = 1 << 19;

pub fn collect(rope: &Rope, around: usize, out: &mut HashSet<String>) {
    let at = rope.byte_to_char(around.min(rope.len_bytes()));
    let from = at.saturating_sub(BUDGET / 2);
    let to = (at + BUDGET / 2).min(rope.len_chars());
    let mut word = String::new();
    for c in rope.slice(from..to).chars() {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            if word.chars().count() >= MIN_LEN {
                out.insert(std::mem::take(&mut word));
            }
            word.clear();
        }
    }
    if word.chars().count() >= MIN_LEN {
        out.insert(word);
    }
}
