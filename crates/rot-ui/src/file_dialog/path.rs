use super::*;

pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

pub fn resolve(text: &str, cwd: &Path, home: &Path) -> PathBuf {
    let t = text.trim();
    let p = if t == "~" {
        home.to_path_buf()
    } else if let Some(rest) = t.strip_prefix("~/") {
        home.join(rest)
    } else if t.starts_with('/') {
        PathBuf::from(t)
    } else {
        cwd.join(t)
    };
    normalize(&p)
}

pub fn segments(path: &Path) -> Vec<String> {
    let mut v = vec!["/".to_string()];
    v.extend(path.components().filter_map(|c| match c {
        Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
        _ => None,
    }));
    v
}

pub fn path_of_segment(path: &Path, i: usize) -> PathBuf {
    let mut p = PathBuf::from("/");
    p.extend(
        path.components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_os_string()),
                _ => None,
            })
            .take(i),
    );
    p
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub text: String,

    pub candidates: Vec<String>,
}

pub fn complete(text: &str, cwd: &Path, home: &Path, dirs_only: bool) -> Completion {
    let (head, prefix) = match text.rfind('/') {
        Some(i) => (&text[..=i], &text[i + 1..]),
        None => ("", text),
    };
    let dir = if head.is_empty() {
        cwd.to_path_buf()
    } else {
        resolve(head, cwd, home)
    };
    let mut names: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.path().is_dir();
            let shown = prefix.starts_with('.') || !name.starts_with('.');
            (shown && name.starts_with(prefix) && (is_dir || !dirs_only)).then_some((name, is_dir))
        })
        .collect();
    names.sort_by_cached_key(|a| a.0.to_lowercase());
    let common = names
        .iter()
        .map(|(n, _)| n.as_str())
        .reduce(|a, b| {
            let n = a
                .char_indices()
                .zip(b.chars())
                .take_while(|((_, x), y)| x == y)
                .last()
                .map_or(0, |((i, c), _)| i + c.len_utf8());
            &a[..n]
        })
        .unwrap_or(prefix)
        .to_string();
    let mut out = format!("{head}{common}");
    if let [(only, true)] = names.as_slice()
        && *only == common
    {
        out.push('/');
    }
    Completion {
        text: out,
        candidates: names
            .into_iter()
            .map(|(n, d)| if d { format!("{n}/") } else { n })
            .collect(),
    }
}
