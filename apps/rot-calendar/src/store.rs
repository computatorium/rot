use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rot_core::ical::{self, Component};
use rot_sys::fsutil;
use rot_ui::Rgba;

use crate::model::{Item, new_uid};

pub(crate) const ITEM_CAP: u64 = 8 << 20;

#[derive(Clone, Debug)]
pub struct Calendar {
    pub id: String,
    pub name: String,
    pub color: Rgba,
    pub dir: PathBuf,
    pub items: Vec<Item>,
    pub visible: bool,
}

#[derive(Default)]
pub struct Loaded {
    pub calendars: Vec<Calendar>,
    pub problems: Vec<String>,
}

pub fn root() -> Result<PathBuf> {
    Ok(fsutil::xdg_data_home()?.join("rot/calendars"))
}

fn hidden_file() -> Result<PathBuf> {
    Ok(fsutil::xdg_state_home()?.join("rot/calendar-hidden"))
}

pub fn read_hidden() -> HashSet<String> {
    hidden_file()
        .ok()
        .and_then(|p| fsutil::read_opt(&p).ok().flatten())
        .map(|t| t.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

pub fn write_hidden(calendars: &[Calendar]) -> Result<()> {
    let text: String = calendars
        .iter()
        .filter(|c| !c.visible)
        .map(|c| format!("{}\n", c.id))
        .collect();
    fsutil::atomic_write(&hidden_file()?, text.as_bytes(), 0o644)
}

pub fn default_color(index: usize, tokens: &rot_ui::Tokens) -> Rgba {
    let c = &tokens.colors;
    let palette = [c.accent, c.success, c.warning, c.urgent, c.info];
    palette
        .get(index % palette.len())
        .copied()
        .unwrap_or(c.accent)
}

fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_owned();
    if s.is_empty() { "calendar".into() } else { s }
}

fn read_calendar(
    dir: &Path,
    hidden: &HashSet<String>,
    fallback: Rgba,
    problems: &mut Vec<String>,
) -> Calendar {
    let id = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = fsutil::read_opt(&dir.join("displayname"))
        .ok()
        .flatten()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| id.clone());
    let color = fsutil::read_opt(&dir.join("color"))
        .ok()
        .flatten()
        .and_then(|t| Rgba::parse(t.trim()).ok())
        .unwrap_or(fallback);
    let mut items = Vec::new();
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ics")))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    for path in files {
        let parsed =
            fsutil::read_capped(&path, ITEM_CAP).and_then(|t| Item::from_text(path.clone(), &t));
        match parsed {
            Ok(item) => items.push(item),
            Err(e) => problems.push(format!("{}: {e:#}", path.display())),
        }
    }
    Calendar {
        visible: !hidden.contains(&id),
        id,
        name,
        color,
        dir: dir.to_path_buf(),
        items,
    }
}

pub fn load(tokens: &rot_ui::Tokens) -> Result<Loaded> {
    let root = root()?;
    let hidden = read_hidden();
    let mut out = Loaded::default();
    let mut dirs: Vec<PathBuf> = fs::read_dir(&root)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    if dirs.is_empty() {
        let cal = create(&root, "Personal", default_color(0, tokens))?;
        dirs.push(cal.dir);
    }
    for (i, d) in dirs.iter().enumerate() {
        let fallback = default_color(i, tokens);
        out.calendars
            .push(read_calendar(d, &hidden, fallback, &mut out.problems));
    }
    Ok(out)
}

pub fn create(root: &Path, name: &str, color: Rgba) -> Result<Calendar> {
    let base = slug(name);
    let mut id = base.clone();
    let mut n = 2;
    while root.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    let dir = root.join(&id);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let cal = Calendar {
        id,
        name: name.to_owned(),
        color,
        dir,
        items: Vec::new(),
        visible: true,
    };
    write_meta(&cal)?;
    Ok(cal)
}

pub fn write_meta(cal: &Calendar) -> Result<()> {
    fsutil::atomic_write(&cal.dir.join("displayname"), cal.name.as_bytes(), 0o644)?;
    fsutil::atomic_write(&cal.dir.join("color"), cal.color.hex().as_bytes(), 0o644)
}

pub fn remove(cal: &Calendar) -> Result<()> {
    fs::remove_dir_all(&cal.dir).with_context(|| format!("removing {}", cal.dir.display()))
}

fn file_name(uid: &str) -> String {
    let s: String = uid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '@' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_start_matches('.').to_owned();
    format!("{}.ics", if s.is_empty() { new_uid() } else { s })
}

pub fn write_item(cal: &Calendar, item: &mut Item) -> Result<()> {
    if item.path.as_os_str().is_empty() {
        item.path = cal.dir.join(file_name(&item.uid()));
    }
    fsutil::atomic_write(&item.path, item.text().as_bytes(), 0o644)
}

pub fn delete_item(item: &Item) -> Result<()> {
    match fs::remove_file(&item.path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing {}", item.path.display())),
    }
}

pub fn parse_import(text: &str) -> Result<Vec<Item>> {
    let mut items: Vec<(String, Item)> = Vec::new();
    for vcal in ical::parse(text)? {
        if vcal.name != "VCALENDAR" {
            continue;
        }
        let zones: Vec<Component> = vcal
            .children
            .iter()
            .filter(|c| c.name == "VTIMEZONE")
            .cloned()
            .collect();
        for c in vcal.children {
            if c.name != "VEVENT" && c.name != "VTODO" {
                continue;
            }
            let uid = c.text("UID").unwrap_or_else(new_uid);
            let mut c = c;
            if c.get("UID").is_none() {
                c.props.push(ical::Prop::new("UID", uid.clone()));
            }
            match items.iter_mut().find(|(u, _)| *u == uid) {
                Some((_, item)) => item.cal.children.push(c),
                None => {
                    let mut cal = Component::calendar();
                    cal.children.extend(zones.iter().cloned());
                    cal.children.push(c);
                    items.push((
                        uid,
                        Item {
                            path: PathBuf::new(),
                            cal,
                        },
                    ));
                }
            }
        }
    }
    Ok(items.into_iter().map(|(_, i)| i).collect())
}

pub fn export(cal: &Calendar) -> String {
    let mut out = Component::calendar();
    out.props.push(ical::Prop::text("X-WR-CALNAME", &cal.name));
    let mut zones: Vec<String> = Vec::new();
    for item in &cal.items {
        for c in &item.cal.children {
            if c.name == "VTIMEZONE" {
                let id = c.text("TZID").unwrap_or_default();
                if zones.contains(&id) {
                    continue;
                }
                zones.push(id);
            }
            out.children.push(c.clone());
        }
    }
    out.children.sort_by_key(|c| c.name != "VTIMEZONE");
    out.write()
}
