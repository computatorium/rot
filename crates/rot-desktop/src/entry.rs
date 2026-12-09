//! Desktop Entry files: discovery, parsing of the spec subset a launcher
//! needs, Exec field codes and visibility.
//!
//! Spec: <https://specifications.freedesktop.org/desktop-entry-spec/latest/>

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A launchable application.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Desktop file id (`org.gnome.Foo.desktop`, subdirs joined with `-`).
    pub id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub keywords: Vec<String>,
    /// `MimeType=`: the types the application says it opens.
    pub mime_types: Vec<String>,
    /// `Categories=` (`TerminalEmulator` marks a terminal).
    pub categories: Vec<String>,
    /// `Exec=` split into arguments, field codes unexpanded; see
    /// [`Entry::command`].
    pub exec: Vec<String>,
    /// `Icon=` (for `%i`).
    pub icon: Option<String>,
    /// The desktop file's path (for `%k`).
    pub file: String,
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

impl Entry {
    /// The commands that open `files` (none: just start the application).
    /// Field codes per the spec: `%F`/`%U` take all files in one command;
    /// with only `%f`/`%u` there is one command per file; `%i` becomes
    /// `--icon <Icon>` (nothing without an icon), `%c` the name, `%k` the
    /// desktop file, `%%` a `%`; deprecated and unknown codes are removed
    /// (an argument that was only such a code disappears). Inside a longer
    /// argument `%F`/`%U` stand for the files joined by spaces. Terminal
    /// wrapping is up to the caller.
    pub fn command(&self, files: &[PathBuf]) -> Vec<Vec<String>> {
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
        let groups: Vec<&[PathBuf]> = if has(&['F', 'U']) || files.is_empty() || !has(&['f', 'u']) {
            vec![files]
        } else {
            files.chunks(1).collect()
        };
        groups.into_iter().map(|g| self.expand(g)).collect()
    }

    /// The program (first argument), without a directory.
    pub fn program(&self) -> &str {
        let p = self.exec.first().map_or("", String::as_str);
        p.rsplit('/').next().unwrap_or(p)
    }

    fn expand(&self, files: &[PathBuf]) -> Vec<String> {
        let path = |f: &PathBuf| f.to_string_lossy().into_owned();
        let uris = || files.iter().map(|f| file_uri(f));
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
                    // Deprecated and unknown codes expand to nothing.
                    Some(_) | None => {}
                }
            }
            out.push(s);
        }
        out
    }
}

/// `file://` URI of an absolute path (RFC 3986: unreserved characters and
/// `/` stay, the rest is percent-encoded byte by byte).
pub fn file_uri(p: &Path) -> String {
    format!(
        "file://{}",
        percent_encode_bytes(std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str()))
    )
}

/// Encode a path for a `file://` URI.
pub fn percent_encode(p: &str) -> String {
    percent_encode_bytes(p.as_bytes())
}

/// Byte-wise [`percent_encode`]: a path that is not UTF-8 survives.
pub fn percent_encode_bytes(p: &[u8]) -> String {
    let mut out = String::with_capacity(p.len());
    for &b in p {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode `%XX` escapes to the bytes they stand for (malformed escapes stay
/// as they are).
pub fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let mut rest = s.as_bytes();
    let mut out = Vec::with_capacity(rest.len());
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    while let Some((&c, tail)) = rest.split_first() {
        if c == b'%'
            && let [h, l, ..] = *tail
            && let (Some(h), Some(l)) = (hex(h), hex(l))
        {
            out.push(h * 16 + l);
            rest = tail.get(2..).unwrap_or_default();
        } else {
            out.push(c);
            rest = tail;
        }
    }
    out
}

/// The path a `file://` URI's escaped part names (bytes, not necessarily UTF-8).
pub fn percent_decode_path(s: &str) -> PathBuf {
    PathBuf::from(
        <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(percent_decode_bytes(s)),
    )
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
    parse_with(id, file, text, locales, desktops, exists, false)
}

/// [`parse`]; `menu_hidden` also accepts `NoDisplay` entries (still
/// launchable, e.g. as a MIME handler).
fn parse_with(
    id: &str,
    file: &str,
    text: &str,
    locales: &[String],
    desktops: &[String],
    exists: &dyn Fn(&str) -> bool,
    menu_hidden: bool,
) -> Option<Entry> {
    let mut in_main = false;
    let mut name: (Option<String>, usize) = (None, usize::MAX);
    let mut generic: (Option<String>, usize) = (None, usize::MAX);
    let mut keywords: (Vec<String>, usize) = (Vec::new(), usize::MAX);
    let mut mime_types = Vec::new();
    let mut categories = Vec::new();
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
    })
}

/// XDG data directories in precedence order: `$XDG_DATA_HOME` (default
/// `~/.local/share`), then `$XDG_DATA_DIRS` (default
/// `/usr/local/share:/usr/share`).
pub fn data_dirs() -> Vec<PathBuf> {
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
    v
}

/// Application directories: `applications/` of each [`data_dirs`] entry.
pub fn app_dirs() -> Vec<PathBuf> {
    data_dirs()
        .into_iter()
        .map(|d| d.join("applications"))
        .collect()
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

/// Whether a `TryExec` program exists.
fn installed(p: &str) -> bool {
    if p.starts_with('/') {
        Path::new(p).exists()
    } else {
        rot_sys::tools::find(p).is_some()
    }
}

/// The entry with desktop file id `id` from the application directories,
/// `NoDisplay` ones included (a MIME handler or terminal need not be in
/// menus).
pub fn load_id(id: &str) -> Option<Entry> {
    // The id names `a-b.desktop` as `a/b.desktop` or `a-b.desktop`.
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
    let text = std::fs::read_to_string(&path).ok()?;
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

/// Every launchable application, by name (`load_all` over [`app_dirs`]).
pub fn load_apps() -> Vec<Entry> {
    load_all(
        find_files(&app_dirs()),
        &locale_keys(&env_locale()),
        &current_desktops(),
    )
}

/// Read and parse every entry, using up to 4 threads. Unreadable or hidden
/// files are skipped. Sorted by name.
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

    #[test]
    fn non_utf8_paths_round_trip_through_file_uris() {
        use std::os::unix::ffi::OsStringExt;
        let p = PathBuf::from(std::ffi::OsString::from_vec(
            b"/tmp/caf\xe9 \xff.txt".to_vec(),
        ));
        let uri = file_uri(&p);
        assert_eq!(uri, "file:///tmp/caf%E9%20%FF.txt");
        assert_eq!(percent_decode_path(uri.strip_prefix("file://").unwrap()), p);
    }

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

    fn cmds(exec: &str, files: &[&str]) -> Vec<Vec<String>> {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        p(&format!("{BASE}Icon=folder\nExec={exec}\n"))
            .unwrap()
            .command(&files)
    }

    #[test]
    fn field_codes_without_files() {
        assert_eq!(
            cmds("nautilus --new-window %U", &[]),
            [["nautilus", "--new-window"]]
        );
        assert_eq!(
            cmds("app %i --name=%c --file=%f %F %u %k 100%% %d %m", &[]),
            [[
                "app",
                "--icon",
                "folder",
                "--name=Files",
                "--file=",
                "/usr/share/applications/a.desktop",
                "100%"
            ]]
        );
        let e = p(&format!("{BASE}Exec=app %i\n")).unwrap();
        assert_eq!(e.command(&[]), [["app"]], "%i without Icon vanishes");
        assert_eq!(e.program(), "app");
    }

    #[test]
    fn list_codes_take_every_file_in_one_command() {
        assert_eq!(
            cmds("viewer %F", &["/a b", "/c"]),
            [["viewer", "/a b", "/c"]]
        );
        assert_eq!(
            cmds("browser --new-window %U", &["/tmp/a b", "/tmp/\u{fc}"]),
            [[
                "browser",
                "--new-window",
                "file:///tmp/a%20b",
                "file:///tmp/%C3%BC"
            ]]
        );
        // A list code wins over a single one.
        assert_eq!(cmds("x %f %F", &["/a", "/b"]), [["x", "/a", "/a", "/b"]]);
    }

    #[test]
    fn single_codes_make_one_command_per_file() {
        assert_eq!(
            cmds("view --open=%f", &["/a", "/b c"]),
            [["view", "--open=/a"], ["view", "--open=/b c"]]
        );
        assert_eq!(
            cmds("player %u", &["/m/a.ogg", "/m/b.ogg"]),
            [["player", "file:///m/a.ogg"], ["player", "file:///m/b.ogg"]]
        );
        // No file code: one command, the files are not passed.
        assert_eq!(cmds("clock", &["/a", "/b"]), [["clock"]]);
    }

    #[test]
    fn exec_quoting_and_escapes() {
        let e = p(&format!(
            "{BASE}Exec=\"/opt/My App/run\" --title \"say \\\\\"hi\\\\\"\"\n"
        ))
        .unwrap();
        assert_eq!(e.exec, ["/opt/My App/run", "--title", "say \"hi\""]);
        assert!(p(&format!("{BASE}Exec=\"unterminated\n")).is_none());
        assert!(p(&format!("{BASE}Exec=%U\n")).is_none(), "no program");
        // Quoted arguments with spaces survive expansion untouched.
        let e = p(&format!("{BASE}Exec=\"/opt/My App/run\" \"%f\" %%\n")).unwrap();
        assert_eq!(
            e.command(&[PathBuf::from("/x y")]),
            [["/opt/My App/run", "/x y", "%"]]
        );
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
        assert_eq!((e.name.as_str(), e.exec[0].as_str()), ("Files", "x"));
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
