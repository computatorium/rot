//! Widths from unicode-width, breaks on grapheme clusters; nothing here truncates.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

fn split_word(word: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut w = 0;
    for g in word.graphemes(true) {
        let gw = width(g);
        if w + gw > max && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            w = 0;
        }
        cur.push_str(g);
        w += gw;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Explicit newlines start new lines; a paragraph's indentation continues on its wrapped lines.
pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut out = Vec::new();
    for para in text.split('\n') {
        let para = clean(para);
        let body = para.trim_start_matches(' ');
        let indent_w = (para.len() - body.len()).min(max.saturating_sub(1).min(max / 2));
        let indent = " ".repeat(indent_w);
        let avail = max - indent_w;
        let mut line = indent.clone();
        let mut lw = 0usize;
        let mut any = false;
        for word in body.split(' ').filter(|w| !w.is_empty()) {
            let ww = width(word);
            if lw > 0 && lw + 1 + ww <= avail {
                line.push(' ');
                line.push_str(word);
                lw += 1 + ww;
                continue;
            }
            if lw > 0 {
                out.push(std::mem::replace(&mut line, indent.clone()));
                lw = 0;
            }
            if ww <= avail {
                line.push_str(word);
                lw = ww;
            } else {
                let pieces = split_word(word, avail);
                let n = pieces.len();
                for (i, p) in pieces.into_iter().enumerate() {
                    if i + 1 < n {
                        out.push(format!("{indent}{p}"));
                    } else {
                        lw = width(&p);
                        line.push_str(&p);
                    }
                }
            }
            any = true;
        }
        if any || out.is_empty() || !line.trim().is_empty() {
            out.push(line);
        } else {
            out.push(String::new());
        }
    }
    out
}

/// The visible tail of `s` within `max` columns, and the columns cut off on the left.
pub fn tail_fit(s: &str, max: usize) -> (String, usize) {
    let total = width(s);
    if total <= max {
        return (s.to_string(), 0);
    }
    let mut cut = 0;
    let mut rest = s;
    for g in s.graphemes(true) {
        if total - cut <= max {
            break;
        }
        cut += width(g);
        rest = &rest[g.len()..];
    }
    (rest.to_string(), cut)
}

pub fn pad(s: &str, w: usize) -> String {
    let cur = width(s);
    if cur >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - cur))
    }
}
