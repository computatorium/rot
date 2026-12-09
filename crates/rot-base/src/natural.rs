use std::cmp::Ordering;

fn run(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    s.split_at(end)
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else {
            return b.is_empty().cmp(&a.is_empty());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let ((da, ra), (db, rb)) = (run(a), run(b));
            let (ta, tb) = (da.trim_start_matches('0'), db.trim_start_matches('0'));
            let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
            if o != Ordering::Equal {
                return o;
            }
            (a, b) = (ra, rb);
        } else {
            let o = x.to_lowercase().cmp(y.to_lowercase());
            if o != Ordering::Equal {
                return o;
            }
            (a, b) = (
                a.get(x.len_utf8()..).unwrap_or(""),
                b.get(y.len_utf8()..).unwrap_or(""),
            );
        }
    }
}
