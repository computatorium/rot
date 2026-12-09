use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

pub fn prev_grapheme(text: &str, i: usize) -> usize {
    let i = i.min(text.len());
    let mut c = GraphemeCursor::new(i, text.len(), true);
    c.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
}

pub fn next_grapheme(text: &str, i: usize) -> usize {
    let i = i.min(text.len());
    let mut c = GraphemeCursor::new(i, text.len(), true);
    c.next_boundary(text, 0)
        .ok()
        .flatten()
        .unwrap_or(text.len())
}

pub fn is_grapheme_boundary(text: &str, i: usize) -> bool {
    if i > text.len() {
        return false;
    }
    GraphemeCursor::new(i, text.len(), true)
        .is_boundary(text, 0)
        .unwrap_or(false)
}

pub fn prev_word(text: &str, i: usize) -> usize {
    let i = i.min(text.len());
    let mut last = 0;
    for (start, w) in text.split_word_bound_indices() {
        if start >= i {
            break;
        }
        if w.chars().any(char::is_alphanumeric) {
            last = start;
        }
    }
    last
}

pub fn next_word(text: &str, i: usize) -> usize {
    let i = i.min(text.len());
    for (start, w) in text.split_word_bound_indices() {
        let end = start + w.len();
        if end > i && w.chars().any(char::is_alphanumeric) {
            return end;
        }
    }
    text.len()
}
