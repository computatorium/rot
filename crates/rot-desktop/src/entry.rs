use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rot_core::uri::file_uri;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub exec: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub keywords: Vec<String>,

    pub mime_types: Vec<String>,

    pub categories: Vec<String>,

    pub exec: Vec<String>,

    pub icon: Option<String>,

    pub file: String,
    pub terminal: bool,

    pub path: Option<String>,
    pub actions: Vec<Action>,
}

pub fn locale_keys(locale: &str) -> Vec<String> {
    let (l, modifier) = match locale.split_once('@') {
        Some((b, m)) => (b, Some(m)),
        None => (locale, None),
    };
    let base = l.split('.').next().unwrap_or("");
    let (lang, country) = match base.split_once('_') {
        Some((a, c)) => (a, Some(c)),
        None => (base, None),
    };
    if lang.is_empty() || lang == "C" || lang == "POSIX" {
        return Vec::new();
    }
    let mut v = Vec::new();
    if let (Some(c), Some(m)) = (country, modifier) {
        v.push(format!("{lang}_{c}@{m}"));
    }
    if let Some(c) = country {
        v.push(format!("{lang}_{c}"));
    }
    if let Some(m) = modifier {
        v.push(format!("{lang}@{m}"));
    }
    v.push(lang.to_string());
    v
}

pub fn env_locale() -> String {
    for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k)
            && !v.is_empty()
        {
            return v;
        }
    }
    String::new()
}

pub fn current_desktops() -> Vec<String> {
    rot_sys::fsutil::xdg_current_desktops()
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn list(v: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = v.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some(';') => cur.push(';'),
                Some(o) => {
                    cur.push('\\');
                    cur.push(o);
                }
                None => {}
            },
            ';' => out.push(unescape(&std::mem::take(&mut cur))),
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(unescape(&cur));
    }
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

pub fn split_exec(exec: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut it = exec.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                in_word = true;
                loop {
                    match it.next()? {
                        '"' => break,
                        '\\' => match it.next()? {
                            e @ ('"' | '`' | '$' | '\\') => cur.push(e),
                            o => {
                                cur.push('\\');
                                cur.push(o);
                            }
                        },
                        o => cur.push(o),
                    }
                }
            }
            ' ' | '\t' => {
                if in_word {
                    args.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        args.push(cur);
    }
    Some(args)
}

impl Entry {
    pub fn command(&self, files: &[PathBuf]) -> Vec<Vec<String>> {
        let targets: Vec<(String, String)> = files
            .iter()
            .map(|f| (f.to_string_lossy().into_owned(), file_uri(f)))
            .collect();
        self.commands(&targets)
    }

    pub fn command_uris(&self, uris: &[String]) -> Vec<Vec<String>> {
        let targets: Vec<(String, String)> = uris.iter().map(|u| (u.clone(), u.clone())).collect();
        self.commands(&targets)
    }

    fn commands(&self, targets: &[(String, String)]) -> Vec<Vec<String>> {
        let has = |codes: &[char]| {
            self.exec.iter().any(|a| {
                let mut it = a.chars();
                while let Some(c) = it.next() {
                    if c == '%' && it.next().is_some_and(|n| codes.contains(&n)) {
                        return true;
                    }
                }
                false
            })
        };
        let groups: Vec<&[(String, String)]> =
            if has(&['F', 'U']) || targets.is_empty() || !has(&['f', 'u']) {
                vec![targets]
            } else {
                targets.chunks(1).collect()
            };
        groups.into_iter().map(|g| self.expand(g)).collect()
    }

    pub fn action_command(&self, id: &str, files: &[PathBuf]) -> Option<Vec<Vec<String>>> {
        let a = self.actions.iter().find(|a| a.id == id)?;
        let mut as_entry = self.clone();
        as_entry.exec = a.exec.clone();
        as_entry.icon = a.icon.clone().or_else(|| self.icon.clone());
        as_entry.actions.clear();
        Some(as_entry.command(files))
    }

    pub fn program(&self) -> &str {
        let p = self.exec.first().map_or("", String::as_str);
        p.rsplit('/').next().unwrap_or(p)
    }

    fn expand(&self, files: &[(String, String)]) -> Vec<String> {
        let path = |f: &(String, String)| f.0.clone();
        let uris = || files.iter().map(|f| f.1.clone());
        let mut out = Vec::new();
        for a in &self.exec {
            match a.as_str() {
                "%F" => {
                    out.extend(files.iter().map(path));
                    continue;
                }
                "%U" => {
                    out.extend(uris());
                    continue;
                }
                "%f" | "%u" if files.is_empty() => continue,
                "%i" => {
                    if let Some(i) = self.icon.as_deref().filter(|i| !i.is_empty()) {
                        out.push("--icon".into());
                        out.push(i.into());
                    }
                    continue;
                }
                "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
                _ => {}
            }
            let mut s = String::with_capacity(a.len());
            let mut it = a.chars();
            while let Some(c) = it.next() {
                if c != '%' {
                    s.push(c);
                    continue;
                }
                match it.next() {
                    Some('%') => s.push('%'),
                    Some('c') => s.push_str(&self.name),
                    Some('k') => s.push_str(&self.file),
                    Some('i') => s.push_str(self.icon.as_deref().unwrap_or("")),
                    Some('f') => s.extend(files.first().map(path)),
                    Some('u') => s.extend(uris().next()),
                    Some('F') => s.push_str(&files.iter().map(path).collect::<Vec<_>>().join(" ")),
                    Some('U') => s.push_str(&uris().collect::<Vec<_>>().join(" ")),

                    Some(_) | None => {}
                }
            }
            out.push(s);
        }
        out
    }
}

pub fn parse(
    id: &str,
    file: &str,
    text: &str,
    locales: &[String],
    desktops: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Option<Entry> {
    parse_with(id, file, text, locales, desktops, exists, false)
}

fn parse_with(
    id: &str,
    file: &str,
    text: &str,
    locales: &[String],
    desktops: &[String],
    exists: &dyn Fn(&str) -> bool,
    menu_hidden: bool,
) -> Option<Entry> {
    let mut section = Section::Other;
    let mut action_ids: Vec<String> = Vec::new();
    let mut raw_actions: Vec<RawAction> = Vec::new();

    let mut name: (Option<String>, usize) = (None, usize::MAX);
    let mut generic: (Option<String>, usize) = (None, usize::MAX);
    let mut keywords: (Vec<String>, usize) = (Vec::new(), usize::MAX);
    let mut mime_types = Vec::new();
    let mut categories = Vec::new();
    let (mut exec, mut try_exec, mut icon, mut path) = (None, None, None, None);
    let mut kind = None;
    let (mut terminal, mut hidden) = (false, false);
    let (mut only, mut not) = (None::<Vec<String>>, Vec::new());

    let rank = |loc: Option<&str>| -> Option<usize> {
        match loc {
            None => Some(locales.len()),
            Some(l) => locales.iter().position(|x| x == l),
        }
    };
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let header = line.trim_end();
            section = if header == "[Desktop Entry]" {
                Section::Main
            } else if let Some(id) = header
                .strip_prefix("[Desktop Action ")
                .and_then(|h| h.strip_suffix(']'))
            {
                raw_actions.push(RawAction::new(id));
                Section::Action
            } else {
                Section::Other
            };
            continue;
        }
        if section == Section::Other {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let (k, v) = (k.trim_end(), v.trim());
        let (key, loc) = match k.split_once('[') {
            Some((b, l)) => (b, Some(l.trim_end_matches(']'))),
            None => (k, None),
        };
        if section == Section::Action {
            let Some(a) = raw_actions.last_mut() else {
                continue;
            };
            match key {
                "Name" => {
                    if let Some(r) = rank(loc).filter(|r| *r < a.name.1) {
                        a.name = (Some(unescape(v)), r);
                    }
                }
                "Icon" if loc.is_none() => a.icon = Some(unescape(v)),
                "Exec" if loc.is_none() => a.exec = Some(unescape(v)),
                _ => {}
            }
            continue;
        }
        match key {
            "Actions" if loc.is_none() => action_ids = list(v),
            "Name" | "GenericName" | "Keywords" => {
                let Some(r) = rank(loc) else { continue };
                match key {
                    "Name" if r < name.1 => name = (Some(unescape(v)), r),
                    "GenericName" if r < generic.1 => generic = (Some(unescape(v)), r),
                    "Keywords" if r < keywords.1 => keywords = (list(v), r),
                    _ => {}
                }
            }
            _ if loc.is_some() => {}
            "Type" => kind = Some(v.to_string()),
            "Exec" => exec = Some(unescape(v)),
            "MimeType" => mime_types = list(v),
            "Categories" => categories = list(v),
            "TryExec" => try_exec = Some(unescape(v)),
            "Icon" => icon = Some(unescape(v)),
            "Path" => path = Some(unescape(v)).filter(|p| !p.is_empty()),
            "Terminal" => terminal = v == "true",
            "Hidden" => hidden |= v == "true",
            "NoDisplay" => hidden |= v == "true" && !menu_hidden,
            "OnlyShowIn" => only = Some(list(v)),
            "NotShowIn" => not = list(v),
            _ => {}
        }
    }
    if kind.as_deref() != Some("Application") || hidden {
        return None;
    }
    let shown_here = |l: &Vec<String>| {
        l.iter()
            .any(|d| desktops.iter().any(|c| c.eq_ignore_ascii_case(d)))
    };
    if only.as_ref().is_some_and(|o| !shown_here(o)) || shown_here(&not) {
        return None;
    }
    if let Some(t) = &try_exec
        && !exists(t)
    {
        return None;
    }
    let name = name.0.filter(|n| !n.is_empty())?;
    let exec = split_exec(&exec?)?;
    if exec
        .first()
        .is_none_or(|p| p.is_empty() || p.starts_with('%'))
    {
        return None;
    }
    let actions = action_ids
        .iter()
        .filter_map(|aid| {
            let Some(raw) = raw_actions.iter().find(|r| r.id == *aid) else {
                eprintln!("{file}: Actions lists {aid} but there is no [Desktop Action {aid}]");
                return None;
            };
            let name = raw.name.0.clone().filter(|n| !n.is_empty())?;
            let exec = split_exec(raw.exec.as_deref()?)?;
            if exec
                .first()
                .is_none_or(|p| p.is_empty() || p.starts_with('%'))
            {
                return None;
            }
            Some(Action {
                id: aid.clone(),
                name,
                icon: raw.icon.clone().filter(|i| !i.is_empty()),
                exec,
            })
        })
        .collect();
    Some(Entry {
        id: id.to_string(),
        name,
        generic_name: generic.0.filter(|g| !g.is_empty()),
        keywords: keywords.0,
        mime_types,
        categories,
        exec,
        icon: icon.filter(|i| !i.is_empty()),
        file: file.to_string(),
        terminal,
        path,
        actions,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Other,
    Main,
    Action,
}

struct RawAction {
    id: String,
    name: (Option<String>, usize),
    icon: Option<String>,
    exec: Option<String>,
}

impl RawAction {
    fn new(id: &str) -> RawAction {
        RawAction {
            id: id.to_string(),
            name: (None, usize::MAX),
            icon: None,
            exec: None,
        }
    }
}

pub fn data_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = rot_sys::fsutil::xdg_data_home().ok().into_iter().collect();
    v.extend(rot_sys::fsutil::xdg_data_dirs());
    v
}

pub fn app_dirs() -> Vec<PathBuf> {
    data_dirs()
        .into_iter()
        .map(|d| d.join("applications"))
        .collect()
}

pub fn find_files(dirs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for d in dirs {
        let mut stack = vec![d.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "desktop") {
                    continue;
                }
                let Ok(rel) = p.strip_prefix(d) else { continue };
                let id = rel.to_string_lossy().replace('/', "-");
                if seen.insert(id.clone()) {
                    out.push((id, p));
                }
            }
        }
    }
    out
}

fn installed(p: &str) -> bool {
    if p.starts_with('/') {
        Path::new(p).exists()
    } else {
        rot_sys::tools::find(p).is_some()
    }
}

pub fn load_id(id: &str) -> Option<Entry> {
    if id.contains('/') || !id.ends_with(".desktop") {
        return None;
    }
    let path = app_dirs().into_iter().find_map(|d| {
        let flat = d.join(id);
        if flat.is_file() {
            return Some(flat);
        }
        find_files(std::slice::from_ref(&d))
            .into_iter()
            .find_map(|(i, p)| (i == id).then_some(p))
    })?;
    let text = rot_sys::fsutil::read_capped(&path, 1 << 20).ok()?;
    parse_with(
        id,
        &path.to_string_lossy(),
        &text,
        &locale_keys(&env_locale()),
        &current_desktops(),
        &installed,
        true,
    )
}

pub fn load_apps() -> Vec<Entry> {
    load_all(
        find_files(&app_dirs()),
        &locale_keys(&env_locale()),
        &current_desktops(),
    )
}

pub fn load_all(
    files: Vec<(String, PathBuf)>,
    locales: &[String],
    desktops: &[String],
) -> Vec<Entry> {
    let exists = installed;
    let n = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4);
    let chunk = files.len().div_ceil(n.max(1)).max(16);
    let mut out: Vec<Entry> = std::thread::scope(|s| {
        let hs: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .filter_map(|(id, p)| {
                            let t = rot_sys::fsutil::read_capped(p, 1 << 20).ok()?;
                            parse(id, &p.to_string_lossy(), &t, locales, desktops, &exists)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    out.sort_by_cached_key(|e| e.name.to_lowercase());
    out
}
