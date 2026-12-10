use std::path::{Path, PathBuf};

use rot_core::schema::Source;
use serde_json::{Value, json};

const XKB_LIST: &str = "/usr/share/X11/xkb/rules/base.lst";
const FIRST_PERSON: u32 = 1000;
const NOBODY: u32 = 65534;
const TERMINAL_CATEGORY: &str = "TerminalEmulator";

pub type Options = Vec<(String, String)>;

static LANGUAGES: std::sync::OnceLock<fn() -> Options> = std::sync::OnceLock::new();

pub fn provide_languages(list: fn() -> Options) {
    let _ = LANGUAGES.set(list);
}

pub fn options(source: Source) -> Options {
    let mut out = match source {
        Source::Terminal => terminals(),
        Source::Palette => palettes(),
        Source::IconTheme => themes(false),
        Source::CursorTheme => themes(true),
        Source::Session => sessions(),
        Source::Timezone => rot_core::locale::timezones()
            .iter()
            .map(|n| (n.clone(), n.clone()))
            .collect(),
        Source::XkbModel => xkb("model"),
        Source::XkbLayout => xkb("layout"),
        Source::XkbVariant => xkb("variant"),
        Source::Output => outputs(),
        Source::User => accounts("/etc/passwd", true),
        Source::Group => accounts("/etc/group", false),
        Source::Language => LANGUAGES.get().map(|f| f()).unwrap_or_default(),
    };
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|(id, _)| seen.insert(id.clone()));
    out
}

fn terminals() -> Options {
    let mut out: Options = crate::entry::load_apps()
        .into_iter()
        .filter(|e| e.categories.iter().any(|c| c == TERMINAL_CATEGORY))
        .map(|e| (e.id, e.name))
        .collect();
    out.sort_by_key(|(_, n)| n.to_lowercase());
    out
}

fn palettes() -> Options {
    let themes = rot_core::appearance::themes_dir();
    let mut out: Options = vec![("rot".into(), "Rot".into())];
    if let Ok(own) = rot_theme::Palette::load_dir(&themes.join("palettes")) {
        out.extend(own.into_iter().map(|p| (p.id, p.name)));
    }
    if let Ok(s) = rot_theme::Schemes::load(&themes.join("schemes.json")) {
        let mut imported: Options = s
            .list()
            .iter()
            .map(|sc| (sc.id.clone(), sc.name.clone()))
            .collect();
        imported.sort_by_key(|(_, n)| n.to_lowercase());
        out.extend(imported);
    }
    out
}

fn themes(cursors: bool) -> Options {
    let mut names: Vec<String> = Vec::new();
    for base in crate::icons::base_dirs() {
        let Ok(rd) = std::fs::read_dir(&base) else {
            continue;
        };
        for e in rd.flatten() {
            let p: PathBuf = e.path();
            let has_cursors = p.join("cursors").is_dir();
            let wanted = if cursors {
                has_cursors
            } else {
                p.join("index.theme").is_file() && !is_cursor_only(&p)
            };
            if let (true, Some(n)) = (wanted, p.file_name().and_then(|n| n.to_str())) {
                names.push(n.to_string());
            }
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    names.into_iter().map(|n| (n.clone(), n)).collect()
}

fn is_cursor_only(theme: &Path) -> bool {
    theme.join("cursors").is_dir()
        && rot_sys::fsutil::read_capped(&theme.join("index.theme"), 1 << 20)
            .map(|t| !t.contains("Directories="))
            .unwrap_or(false)
}

fn sessions() -> Options {
    rot_core::greeter::read_sessions(&rot_core::greeter::session_dirs())
        .into_iter()
        .map(|s| (s.command, s.name))
        .collect()
}

fn xkb(section: &str) -> Options {
    let Ok(text) = rot_sys::fsutil::read_capped(Path::new(XKB_LIST), 4 << 20) else {
        return Vec::new();
    };
    let mut inside = false;
    let mut out: Options = Vec::new();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix('!') {
            inside = head.trim() == section;
            continue;
        }
        if !inside {
            continue;
        }
        let mut it = line.split_whitespace();
        let Some(id) = it.next() else { continue };
        let rest: Vec<&str> = it.collect();
        let label = if section == "variant" {
            rest.get(1..).map(|r| r.join(" ")).unwrap_or_default()
        } else {
            rest.join(" ")
        };
        out.push((id.to_string(), format!("{label} ({id})")));
    }
    out.sort_by_key(|(_, n)| n.to_lowercase());
    out
}

fn accounts(file: &str, people: bool) -> Options {
    let Ok(text) = rot_sys::fsutil::read_capped(Path::new(file), 4 << 20) else {
        return Vec::new();
    };
    let mut out: Options = text
        .lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next().filter(|n| !n.is_empty())?;
            let id: u32 = f.nth(1)?.parse().ok()?;
            let listed = !people || id == 0 || (id >= FIRST_PERSON && id != NOBODY);
            listed.then(|| (name.to_string(), name.to_string()))
        })
        .collect();
    out.sort_by_key(|(n, _)| n.to_lowercase());
    out
}

fn outputs() -> Options {
    let Ok(Value::Array(list)) = crate::wm::request(json!({"request": "outputs"})) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|o| o.as_str().or_else(|| o.get("name")?.as_str()))
        .map(|n| (n.to_string(), n.to_string()))
        .collect()
}
