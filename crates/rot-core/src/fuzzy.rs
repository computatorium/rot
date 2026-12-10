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
    best.or_else(|| is_subsequence(hay, needle).then_some(SUBSEQUENCE))
}

const SUBSEQUENCE: Tier = 6;

fn is_subsequence(hay: &str, needle: &str) -> bool {
    if needle.chars().count() < 2 {
        return false;
    }
    let mut chars = hay.chars();
    needle.chars().all(|n| chars.any(|h| h == n))
}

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

pub fn score(query: &str, c: &Candidate) -> Option<Tier> {
    let sec: Vec<&str> = c.secondary.iter().map(String::as_str).collect();
    let mut worst = 0;
    for w in query.split_whitespace() {
        let w = w.to_lowercase();
        worst = worst.max(word_tier(&w, &c.name, &sec)?);
    }
    Some(worst)
}

pub fn score_fields(query: &str, fields: &[(&str, u8)]) -> Option<Tier> {
    let lowered: Vec<(String, u8)> = fields.iter().map(|(f, w)| (f.to_lowercase(), *w)).collect();
    let mut worst = 0;
    for w in query.split_whitespace() {
        let w = w.to_lowercase();
        let best = lowered
            .iter()
            .filter_map(|(f, penalty)| tier_in(f, &w).map(|t| t.saturating_add(*penalty)))
            .min()?;
        worst = worst.max(best);
    }
    Some(worst)
}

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
