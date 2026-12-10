use crate::widgets::{Menu, MenuBar, MenuItem};

pub const RECENT: &str = "recent";
const CLEAR: &str = "recent.clear";
const ITEM: &str = "recent.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentChoice {
    Open(usize),
    Clear,
}

pub fn recent_choice(command: &str) -> Option<RecentChoice> {
    if command == CLEAR {
        return Some(RecentChoice::Clear);
    }
    command
        .strip_prefix(ITEM)?
        .parse()
        .ok()
        .map(RecentChoice::Open)
}

fn shown(path: &str) -> String {
    let name = std::path::Path::new(path)
        .file_name()
        .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    name.replace('&', "&&")
}

pub fn recent_menu<'a>(paths: impl IntoIterator<Item = &'a str>) -> Menu {
    let mut items: Vec<MenuItem> = paths
        .into_iter()
        .take(rot_core::recent::MAX)
        .enumerate()
        .map(|(i, p)| MenuItem::new(shown(p), format!("{ITEM}{i}")))
        .collect();
    if items.is_empty() {
        items.push(MenuItem::new("No recent files", "").disabled());
    } else {
        items.push(MenuItem::separator());
        items.push(MenuItem::new("&Clear recent", CLEAR));
    }
    Menu::new(items)
}

pub fn recent_item<'a>(paths: impl IntoIterator<Item = &'a str>) -> MenuItem {
    MenuItem::submenu_id("Open &recent", RECENT, recent_menu(paths))
}

pub fn set_recent<'a>(bar: &mut MenuBar, paths: impl IntoIterator<Item = &'a str>) -> bool {
    bar.set_submenu(RECENT, &recent_menu(paths))
}
