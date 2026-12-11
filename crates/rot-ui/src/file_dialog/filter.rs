#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<String>,
    pub mimes: Vec<String>,
}

impl Filter {
    pub fn new(name: impl Into<String>, patterns: &[&str]) -> Filter {
        Filter {
            name: name.into(),
            patterns: patterns.iter().map(|p| (*p).to_string()).collect(),
            mimes: Vec::new(),
        }
    }

    pub fn glob(mut self, pattern: impl Into<String>) -> Filter {
        self.patterns.push(pattern.into());
        self
    }

    pub fn mime(mut self, mime: impl Into<String>) -> Filter {
        self.mimes.push(mime.into());
        self
    }

    pub fn matches(&self, name: &str) -> bool {
        if self.patterns.is_empty() && self.mimes.is_empty() {
            return true;
        }
        self.patterns.iter().any(|p| glob_match(p, name)) || {
            let db = rot_desktop::mime::MimeDb::system();
            self.mimes.iter().any(|m| db.name_is_a(name, m))
        }
    }

    pub fn default_extension(&self) -> Option<&str> {
        match (self.patterns.as_slice(), self.mimes.is_empty()) {
            ([p], true) => p
                .strip_prefix("*.")
                .filter(|e| !e.contains(['*', '?', '.'])),
            _ => None,
        }
    }

    pub(super) fn label(&self) -> String {
        if self.patterns.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.patterns.join(", "))
        }
    }
}

pub fn glob_match(pattern: &str, name: &str) -> bool {
    pub(super) fn go(p: &[char], n: &[char]) -> bool {
        match p.split_first() {
            None => n.is_empty(),
            Some(('*', rest)) => (0..=n.len()).any(|i| n.get(i..).is_some_and(|n| go(rest, n))),
            Some(('?', rest)) => n.split_first().is_some_and(|(_, n)| go(rest, n)),
            Some((c, rest)) => n.split_first().is_some_and(|(x, n)| x == c && go(rest, n)),
        }
    }
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    go(&p, &n)
}
