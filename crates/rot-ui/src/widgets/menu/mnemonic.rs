pub fn split_mnemonic(label: &str) -> (String, Option<(usize, char)>) {
    let mut out = String::new();
    let mut mnemonic = None;
    let mut it = label.chars().peekable();
    while let Some(c) = it.next() {
        if c == '&' {
            match it.peek() {
                Some('&') => {
                    it.next();
                    out.push('&');
                }
                Some(&n) if mnemonic.is_none() => {
                    it.next();
                    mnemonic = Some((out.len(), n));
                    out.push(n);
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    (out, mnemonic)
}

pub fn assign_mnemonics(labels: &mut [&mut String]) {
    let mut used: Vec<char> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (n, label) in labels.iter_mut().enumerate() {
        let (plain, mark) = split_mnemonic(label);
        match mark.map(|(_, c)| lower(c)) {
            Some(c) if !used.contains(&c) => used.push(c),
            _ => {
                **label = plain.replace('&', "&&");
                open.push(n);
            }
        }
    }
    for n in open {
        let Some(label) = labels.get_mut(n) else {
            continue;
        };
        let plain = split_mnemonic(label).0;
        let starts = plain
            .char_indices()
            .filter(|(i, c)| {
                c.is_alphanumeric()
                    && plain
                        .get(..*i)
                        .and_then(|h| h.chars().next_back())
                        .is_none_or(|p| !p.is_alphanumeric())
            })
            .map(|(i, _)| i);
        let any = plain
            .char_indices()
            .filter(|(_, c)| c.is_alphanumeric())
            .map(|(i, _)| i);
        let pick = starts.chain(any).find(|i| {
            plain
                .get(*i..)
                .and_then(|t| t.chars().next())
                .is_some_and(|c| !used.contains(&lower(c)))
        });
        let Some(at) = pick else { continue };
        if let Some(c) = plain.get(at..).and_then(|t| t.chars().next()) {
            used.push(lower(c));
        }
        let head = plain.get(..at).unwrap_or("").replace('&', "&&");
        let tail = plain.get(at..).unwrap_or("").replace('&', "&&");
        **label = format!("{head}&{tail}");
    }
}

pub(super) fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}
