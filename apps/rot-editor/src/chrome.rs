use std::path::Path;

use rot_ui::{ItemKind, Menu, MenuBar, MenuItem, MenuSpec, ToolItem};

use crate::file::Eol;

pub const RECENT_PREFIX: &str = "recent:";
pub const EOL_PREFIX: &str = "eol.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Toggles {
    pub side_panel: bool,
    pub wrap: bool,
    pub line_numbers: bool,
    pub whitespace: bool,
    pub toolbar: bool,
    pub read_only: bool,
    pub eol: Eol,
}

pub fn recent_menu(recent: &[String]) -> Menu {
    let mut items: Vec<MenuItem> = recent
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let name = Path::new(p)
                .file_name()
                .map_or_else(|| p.clone(), |n| n.to_string_lossy().into_owned());
            MenuItem::new(name.replace('&', "&&"), format!("{RECENT_PREFIX}{i}"))
        })
        .collect();
    if items.is_empty() {
        items.push(MenuItem::new("(none)", "").disabled());
    } else {
        items.push(MenuItem::separator());
        items.push(MenuItem::new("&Clear list", "clear_recent"));
    }
    Menu::new(items)
}

pub fn set_recent(bar: &mut MenuBar, recent: &[String]) {
    let Some(file) = bar.menu_mut(0) else { return };
    for it in &mut file.items {
        if it.command.is_empty()
            && matches!(it.kind, ItemKind::Submenu(_))
            && it.label.contains("Recent")
        {
            it.kind = ItemKind::Submenu(recent_menu(recent));
        }
    }
}

pub fn menu_bar(recent: &[String], t: Toggles) -> MenuBar {
    let item = |label: &str, cmd: &str| MenuItem::new(label, cmd);
    let sep = MenuItem::separator;
    let file = vec![
        item("&New", "new"),
        item("&Open\u{2026}", "open"),
        MenuItem::submenu("Open &Recent", recent_menu(recent)),
        item("Open &Folder\u{2026}", "open_folder"),
        item("Reopen Closed &Tab", "reopen_closed"),
        sep(),
        item("&Save", "save"),
        item("Save &As\u{2026}", "save_as"),
        item("Save A&ll", "save_all"),
        item("&Reload", "reload"),
        sep(),
        item("Close &Others", "close_others"),
        item("Close A&ll", "close_all"),
    ];
    let edit = vec![
        item("&Undo", "undo"),
        item("&Redo", "redo"),
        sep(),
        item("Cu&t", "cut"),
        item("&Copy", "copy"),
        item("&Paste", "paste"),
        item("Select &All", "select_all"),
        sep(),
        item("&Duplicate Line", "duplicate_line"),
        item("Dele&te Line", "delete_line"),
        item("Move Line &Up", "move_line_up"),
        item("Move Line Do&wn", "move_line_down"),
        item("&Join Lines", "join_lines"),
        item("Select &Line", "select_line"),
        item("Insert Line &Below", "insert_line_below"),
        item("Insert Line A&bove", "insert_line_above"),
        sep(),
        item("&Indent", "indent"),
        item("&Unindent", "outdent"),
        item("Toggle &Comment", "toggle_comment"),
        item("Toggle &Block Comment", "toggle_block_comment"),
        sep(),
        item("U&ppercase", "uppercase"),
        item("L&owercase", "lowercase"),
        item("Capitali&ze", "capitalize"),
        sep(),
        item("&Sort Lines", "sort_lines"),
        item("Sort Lines Descending", "sort_lines_desc"),
        item("Sort and Remove Duplicates", "sort_lines_unique"),
        item("Trim Trailing &Whitespace", "trim_whitespace"),
        item("Convert Indentation to Spaces", "indent_to_spaces"),
        item("Convert Indentation to Tabs", "indent_to_tabs"),
        sep(),
        item("Complete &Word", "complete"),
    ];
    let view = vec![
        MenuItem::new("&Side Panel", "side_panel").checkable(t.side_panel),
        MenuItem::new("&Toolbar", "toolbar").checkable(t.toolbar),
        sep(),
        MenuItem::new("&Wrap Lines", "wrap").checkable(t.wrap),
        MenuItem::new("&Line Numbers", "line_numbers").checkable(t.line_numbers),
        MenuItem::new("Show &Whitespace", "whitespace").checkable(t.whitespace),
        sep(),
        item("Zoom &In", "zoom_in"),
        item("Zoom &Out", "zoom_out"),
        item("&Reset Zoom", "zoom_reset"),
        sep(),
        item("Split &Right", "split_right"),
        item("Split &Down", "split_down"),
        item("&Unsplit", "unsplit"),
        item("Next Tab", "next_tab"),
        item("Previous Tab", "previous_tab"),
        sep(),
        item("&Full Screen", "fullscreen"),
    ];
    let search = vec![
        item("&Find\u{2026}", "find"),
        item("Find and &Replace\u{2026}", "find_replace"),
        item("Find &Next", "find_next"),
        item("Find &Previous", "find_previous"),
        item("Find in &Files\u{2026}", "find_in_files"),
        sep(),
        item("&Go to Line\u{2026}", "goto_line"),
    ];
    let document = vec![
        item("&Language\u{2026}", "language"),
        item("Reopen with &Encoding\u{2026}", "reopen_encoding"),
        item("Save with E&ncoding\u{2026}", "save_encoding"),
        item("&Indentation\u{2026}", "indentation"),
        sep(),
        MenuItem::new("LF (Unix)", format!("{EOL_PREFIX}lf")).radio(1, t.eol == Eol::Lf),
        MenuItem::new("CRLF (Windows)", format!("{EOL_PREFIX}crlf")).radio(1, t.eol == Eol::CrLf),
        MenuItem::new("CR (Classic Mac)", format!("{EOL_PREFIX}cr")).radio(1, t.eol == Eol::Cr),
        sep(),
        MenuItem::new("&Read Only", "read_only").checkable(t.read_only),
    ];
    rot_ui::standard_menu_bar(MenuSpec {
        file,
        edit,
        view,
        menus: vec![
            ("&Search".to_string(), search),
            ("&Document".to_string(), document),
        ],
        ..MenuSpec::default()
    })
}

pub fn toolbar_items(can_undo: bool, can_redo: bool, modified: bool) -> Vec<ToolItem> {
    vec![
        ToolItem::new("new", "New").icon("document-new"),
        ToolItem::new("open", "Open").icon("document-open"),
        ToolItem::new("save", "Save")
            .icon("document-save")
            .enabled(modified),
        ToolItem::separator(),
        ToolItem::new("undo", "Undo")
            .icon("edit-undo")
            .enabled(can_undo),
        ToolItem::new("redo", "Redo")
            .icon("edit-redo")
            .enabled(can_redo),
        ToolItem::separator(),
        ToolItem::new("find", "Find").icon("edit-find"),
    ]
}
