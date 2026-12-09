//! Ranking: prefix > word start > substring, name before secondary fields;
//! ties broken by launch count, then shorter names, then alphabetically.
//!
//! Matching is case-insensitive on simple lower-casing; every
//! whitespace-separated query word must match somewhere (the weakest word
//! decides the tier).

/// Lower is better. `None` = no match.
pub type Tier = u8;

fn tier_in(hay: &str, needle: &str) -> Option<Tier> {
    if needle.is_empty() {
        return Some(0);
    }
    if hay.starts_with(needle) {
        return Some(0);
    }
    let mut best = None;
    for (i, _) in hay.match_indices(needle) {
        let at_word = hay[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        if at_word {
            return Some(1);
        }
        best = Some(2);
    }
    best
}

/// Tier of one query word against a candidate: name fields 0–2, secondary
/// fields (generic name, keywords, program) 3–5.
fn word_tier(word: &str, name: &str, secondary: &[&str]) -> Option<Tier> {
    if let Some(t) = tier_in(name, word) {
        return Some(t);
    }
    secondary
        .iter()
        .filter_map(|s| tier_in(s, word))
        .min()
        .map(|t| t + 3)
}

/// A candidate prepared for matching (lower-cased once).
#[derive(Clone, Debug)]
pub struct Candidate {
    pub name: String,
    pub secondary: Vec<String>,
}

impl Candidate {
    pub fn new(name: &str, secondary: impl IntoIterator<Item = String>) -> Candidate {
        Candidate {
            name: name.to_lowercase(),
            secondary: secondary.into_iter().map(|s| s.to_lowercase()).collect(),
        }
    }
}

/// Score `query` against a candidate.
pub fn score(query: &str, c: &Candidate) -> Option<Tier> {
    let sec: Vec<&str> = c.secondary.iter().map(String::as_str).collect();
    let mut worst = 0;
    for w in query.split_whitespace() {
        let w = w.to_lowercase();
        worst = worst.max(word_tier(&w, &c.name, &sec)?);
    }
    Some(worst)
}

/// Indices of matching candidates, best first. `uses(i)` is the launch
/// count used to break ties.
pub fn rank(query: &str, cands: &[Candidate], uses: impl Fn(usize) -> u32) -> Vec<usize> {
    let mut hits: Vec<(Tier, std::cmp::Reverse<u32>, usize, usize)> = cands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            score(query, c).map(|t| (t, std::cmp::Reverse(uses(i)), c.name.chars().count(), i))
        })
        .collect();
    hits.sort_by(|a, b| {
        (a.0, a.1, a.2)
            .cmp(&(b.0, b.1, b.2))
            .then_with(|| match (cands.get(a.3), cands.get(b.3)) {
                (Some(x), Some(y)) => x.name.cmp(&y.name),
                _ => std::cmp::Ordering::Equal,
            })
    });
    hits.into_iter().map(|h| h.3).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str, sec: &[&str]) -> Candidate {
        Candidate::new(name, sec.iter().map(|s| s.to_string()))
    }

    #[test]
    fn tiers() {
        let fx = c(
            "Firefox Web Browser",
            &["web browser", "internet", "firefox"],
        );
        assert_eq!(score("fire", &fx), Some(0));
        assert_eq!(score("web", &fx), Some(1));
        assert_eq!(score("refo", &fx), Some(2));
        assert_eq!(score("internet", &fx), Some(3));
        assert_eq!(score("ternet", &fx), Some(5));
        assert_eq!(score("zzz", &fx), None);
        assert_eq!(score("", &fx), Some(0));
        assert_eq!(score("FIRE web", &fx), Some(1), "weakest word decides");
        assert_eq!(score("fire zzz", &fx), None, "all words must match");
    }

    #[test]
    fn ranking_order_and_tie_breaks() {
        let cands = vec![
            c("Text Editor", &["gedit"]),    // 0: word start "edit"
            c("Editor", &[]),                // 1: prefix
            c("Kedit", &[]),                 // 2: substring
            c("Credits", &["editing tool"]), // 3: substring "edit" in name
            c("Editing Suite Pro", &[]),     // 4: prefix, longer
            c("Zed", &["code editor"]),      // 5: secondary word start
        ];
        let r = rank("edit", &cands, |_| 0);
        assert_eq!(r, vec![1, 4, 0, 2, 3, 5]);
        // Launch history beats length within a tier.
        let r = rank("edit", &cands, |i| if i == 4 { 7 } else { 0 });
        assert_eq!(&r[..2], &[4, 1]);
        // Equal everything: alphabetical.
        let cands = vec![c("b app", &[]), c("a app", &[])];
        assert_eq!(rank("app", &cands, |_| 0), vec![1, 0]);
    }
}
