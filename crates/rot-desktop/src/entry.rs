//! Desktop Entry files: discovery, parsing of the spec subset a launcher
//! needs, Exec field codes and visibility.
//!
//! Spec: <https://specifications.freedesktop.org/desktop-entry-spec/latest/>

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A launchable application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Desktop file id (`org.gnome.Foo.desktop`, subdirs joined with `-`).
    pub id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub keywords: Vec<String>,
    /// `MimeType=`: the types the application says it opens.
    pub mime_types: Vec<String>,
    /// Program and arguments with field codes expanded/removed.
    pub argv: Vec<String>,
    pub terminal: bool,
    /// Working directory (`Path=`).
    pub path: Option<String>,
}

/// Locale preference list for `Key[locale]` lookup, best first, per the
/// spec's matching rules (`lang_COUNTRY@MOD`, `lang_COUNTRY`, `lang@MOD`,
/// `lang`).
pub fn locale_keys(locale: &str) -> Vec<String> {
    // lang_COUNTRY.ENCODING@MODIFIER; the encoding is ignored.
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

/// The message locale from the environment.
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

/// Current desktops (`XDG_CURRENT_DESKTOP`, colon-separated).
pub fn current_desktops() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Unescape a string value (`\s \n \t \r \\`).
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

/// Split a list value (`a;b\;c;`).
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

/// Tokenize an `Exec` value (after string unescaping) per the spec's
/// quoting rules: double quotes group; inside them `\"`, `` \` ``, `\$`
/// and `\\` are escapes.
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

/// Expand field codes for a launch without files or URLs: `%f %F %u %U`
/// (and the deprecated `%d %D %n %N %v %m`) are removed; `%i` becomes
/// `--icon <Icon>` (or nothing); `%c` the translated name; `%k` the file
/// location; `%%` a literal `%`. An argument that consisted only of a
/// removed code disappears.
pub fn expand_field_codes(
    args: &[String],
    icon: Option<&str>,
    name: &str,
    file: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for a in args {
        match a.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => continue,
            "%i" => {
                if let Some(i) = icon.filter(|i| !i.is_empty()) {
                    out.push("--icon".into());
                    out.push(i.into());
                }
                continue;
            }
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
                Some('c') => s.push_str(name),
                Some('k') => s.push_str(file),
                Some('i') => {
                    if let Some(i) = icon {
                        s.push_str(i);
                    }
                }
                // Other codes (files, URLs, deprecated) expand to nothing.
                Some(_) | None => {}
            }
        }
        out.push(s);
    }
    out
}

/// Parse one desktop file. Returns `None` for anything not to be shown:
/// not `Type=Application`, `Hidden`, `NoDisplay`, desktop restrictions,
/// missing `TryExec`, unparsable `Exec`.
pub fn parse(
    id: &str,
    file: &str,
    text: &str,
    locales: &[String],
    desktops: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Option<Entry> {
    let mut in_main = false;
    let mut name: (Option<String>, usize) = (None, usize::MAX);
    let mut generic: (Option<String>, usize) = (None, usize::MAX);
    let mut keywords: (Vec<String>, usize) = (Vec::new(), usize::MAX);
    let mut mime_types = Vec::new();
    let (mut exec, mut try_exec, mut icon, mut path) = (None, None, None, None);
    let mut kind = None;
    let (mut terminal, mut hidden) = (false, false);
    let (mut only, mut not) = (None::<Vec<String>>, Vec::new());
    // Rank of a key's locale: 0..n for locales, n for the plain key.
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
            in_main = line.trim_end() == "[Desktop Entry]";
            continue;
        }
        if !in_main {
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
        match key {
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
            "TryExec" => try_exec = Some(unescape(v)),
            "Icon" => icon = Some(unescape(v)),
            "Path" => path = Some(unescape(v)).filter(|p| !p.is_empty()),
            "Terminal" => terminal = v == "true",
            "NoDisplay" | "Hidden" => hidden |= v == "true",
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
    let args = split_exec(&exec?)?;
    let argv = expand_field_codes(&args, icon.as_deref(), &name, file);
    if argv.first().is_none_or(|p| p.is_empty()) {
        return None;
    }
    Some(Entry {
        id: id.to_string(),
        name,
        generic_name: generic.0.filter(|g| !g.is_empty()),
        keywords: keywords.0,
        mime_types,
        argv,
        terminal,
        path,
    })
}

/// Application directories in precedence order: `$XDG_DATA_HOME`
/// (default `~/.local/share`), then `$XDG_DATA_DIRS` (default
/// `/usr/local/share:/usr/share`), each with `/applications`.
pub fn app_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        Some(d) => v.push(PathBuf::from(d)),
        None => {
            if let Some(h) = std::env::var_os("HOME") {
                v.push(PathBuf::from(h).join(".local/share"));
            }
        }
    }
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    v.extend(
        dirs.split(':')
            .filter(|d| d.starts_with('/'))
            .map(PathBuf::from),
    );
    v.into_iter().map(|d| d.join("applications")).collect()
}

/// All `(id, path)` pairs, earlier directories shadowing later ones by id.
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

/// Read and parse every entry, using up to 4 threads. Unreadable or hidden
/// files are skipped. Sorted by name.
pub fn load_all(
    files: Vec<(String, PathBuf)>,
    locales: &[String],
    desktops: &[String],
) -> Vec<Entry> {
    let exists = |p: &str| {
        if p.starts_with('/') {
            Path::new(p).exists()
        } else {
            rot_sys::tools::find(p).is_some()
        }
    };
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
                            let t = std::fs::read_to_string(p).ok()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> Option<Entry> {
        parse(
            "a.desktop",
            "/usr/share/applications/a.desktop",
            text,
            &locale_keys("de_DE.UTF-8@euro"),
            &["rot".into()],
            &|t| t == "present",
        )
    }

    const BASE: &str = "[Desktop Entry]\nType=Application\nName=Files\n";

    #[test]
    fn field_codes_are_stripped_or_expanded() {
        let e = p(&format!(
            "{BASE}Icon=folder\nExec=nautilus --new-window %U\n"
        ))
        .unwrap();
        assert_eq!(e.argv, ["nautilus", "--new-window"]);
        let e = p(&format!(
            "{BASE}Icon=folder\nExec=app %i --name=%c --file=%f %F %u %k 100%%\n"
        ))
        .unwrap();
        assert_eq!(
            e.argv,
            [
                "app",
                "--icon",
                "folder",
                "--name=Files",
                "--file=",
                "/usr/share/applications/a.desktop",
                "100%"
            ]
        );
        let e = p(&format!("{BASE}Exec=app %i\n")).unwrap();
        assert_eq!(e.argv, ["app"], "%i without Icon vanishes");
    }

    #[test]
    fn exec_quoting_and_escapes() {
        let e = p(&format!(
            "{BASE}Exec=\"/opt/My App/run\" --title \"say \\\\\"hi\\\\\"\"\n"
        ))
        .unwrap();
        assert_eq!(e.argv, ["/opt/My App/run", "--title", "say \"hi\""]);
        assert!(p(&format!("{BASE}Exec=\"unterminated\n")).is_none());
        assert!(p(&format!("{BASE}Exec=%U\n")).is_none(), "no program");
    }

    #[test]
    fn localized_names_follow_locale_precedence() {
        let t = format!(
            "{BASE}Name[de]=Dateien\nName[de_DE]=Dateien (DE)\nName[fr]=Fichiers\nGenericName=File Manager\nGenericName[de]=Dateiverwaltung\nKeywords=folder;directory;\nKeywords[de]=Ordner;Verzeichnis\\;x;\nExec=x\n"
        );
        let e = p(&t).unwrap();
        assert_eq!(e.name, "Dateien (DE)");
        assert_eq!(e.generic_name.as_deref(), Some("Dateiverwaltung"));
        assert_eq!(e.keywords, ["Ordner", "Verzeichnis;x"]);
        let c = parse("a", "f", &t, &locale_keys("C"), &[], &|_| true).unwrap();
        assert_eq!(c.name, "Files");
        assert_eq!(c.keywords, ["folder", "directory"]);
    }

    #[test]
    fn visibility_rules() {
        assert!(p(&format!("{BASE}Exec=x\nNoDisplay=true\n")).is_none());
        assert!(p(&format!("{BASE}Exec=x\nHidden=true\n")).is_none());
        assert!(p(&format!("{BASE}Exec=x\nOnlyShowIn=GNOME;KDE;\n")).is_none());
        assert!(
            p(&format!("{BASE}Exec=x\nOnlyShowIn=GNOME;Rot;\n")).is_some(),
            "case-insensitive"
        );
        assert!(p(&format!("{BASE}Exec=x\nNotShowIn=rot;\n")).is_none());
        assert!(p(&format!("{BASE}Exec=x\nTryExec=missing\n")).is_none());
        assert!(p(&format!("{BASE}Exec=x\nTryExec=present\n")).is_some());
        assert!(p("[Desktop Entry]\nType=Link\nName=L\nURL=x\n").is_none());
        // Keys of other groups are ignored.
        let e = p(&format!(
            "{BASE}Exec=x\n[Desktop Action new]\nName=New\nExec=y\n"
        ))
        .unwrap();
        assert_eq!((e.name.as_str(), e.argv[0].as_str()), ("Files", "x"));
        let e = p(&format!("{BASE}Exec=x\nTerminal=true\nPath=/tmp\n")).unwrap();
        assert!(e.terminal);
        assert_eq!(e.path.as_deref(), Some("/tmp"));
    }

    #[test]
    fn locale_key_order() {
        assert_eq!(
            locale_keys("sr_RS.UTF-8@latin"),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        assert_eq!(locale_keys("en"), ["en"]);
        assert!(locale_keys("C.UTF-8").is_empty());
    }

    #[test]
    fn ids_and_shadowing() {
        let tmp = std::env::temp_dir().join(format!("rot-launch-test-{}", std::process::id()));
        let a = tmp.join("a/applications");
        let b = tmp.join("b/applications");
        std::fs::create_dir_all(a.join("kde")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("kde/foo.desktop"), "").unwrap();
        std::fs::write(a.join("x.desktop"), "").unwrap();
        std::fs::write(b.join("x.desktop"), "").unwrap();
        std::fs::write(b.join("readme.txt"), "").unwrap();
        let mut f = find_files(&[a.clone(), b.clone()]);
        f.sort();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].0, "kde-foo.desktop");
        assert_eq!(f[1].1, a.join("x.desktop"), "earlier dir wins");
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
