use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Completion {
    pub text: String,
    pub matches: Vec<String>,
}

fn common_prefix(names: &[String]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let mut end = first.len();
    for n in names {
        let common: usize = first
            .chars()
            .zip(n.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        end = end.min(common);
    }
    first.get(..end).unwrap_or_default().to_string()
}

pub fn complete(text: &str, cwd: &Path, home: &Path) -> Completion {
    if text == "~" {
        return Completion {
            text: "~/".to_string(),
            matches: Vec::new(),
        };
    }
    let (head, tail) = match text.rfind('/') {
        Some(i) => text.split_at(i + 1),
        None => ("", text),
    };
    let dir: PathBuf = if head.is_empty() {
        cwd.to_path_buf()
    } else if let Some(rest) = head.strip_prefix("~/") {
        home.join(rest)
    } else if head.starts_with('/') {
        PathBuf::from(head)
    } else {
        cwd.join(head)
    };
    let hidden = tail.starts_with('.');
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(tail) && (hidden || !n.starts_with('.')))
        .collect();
    names.sort();
    match names.as_slice() {
        [] => Completion {
            text: text.to_string(),
            matches: Vec::new(),
        },
        [one] => Completion {
            text: format!("{head}{one}/"),
            matches: Vec::new(),
        },
        many => {
            let lcp = common_prefix(many);
            Completion {
                text: format!("{head}{lcp}"),
                matches: names.iter().map(|n| format!("{head}{n}/")).collect(),
            }
        }
    }
}
