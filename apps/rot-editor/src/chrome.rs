use rot_ui::{MenuBar, MenuItem, MenuSpec, ToolItem, recent_item};

use crate::file::Eol;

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

pub fn menu_bar<'a>(recent: impl IntoIterator<Item = &'a str>, t: Toggles) -> MenuBar {
    let item = |label: &str, cmd: &str| MenuItem::new(label, cmd);
    let sep = MenuItem::separator;
    let file = vec![
        item("New", "new"),
        item("Open\u{2026}", "open"),
        recent_item(recent),
        item("Open folder\u{2026}", "open_folder"),
        item("Reopen closed tab", "reopen_closed"),
        sep(),
        item("Save", "save"),
        item("Save as\u{2026}", "save_as"),
        item("Print\u{2026}", "print"),
        item("Save all", "save_all"),
        item("Reload", "reload"),
        sep(),
        item("Close other tabs", "close_others"),
        item("Close all tabs", "close_all"),
    ];
    let edit = vec![
        item("Undo", "undo"),
        item("Redo", "redo"),
        sep(),
        item("Cut", "cut"),
        item("Copy", "copy"),
        item("Paste", "paste"),
        item("Select all", "select_all"),
        sep(),
        item("Duplicate line", "duplicate_line"),
        item("Delete line", "delete_line"),
        item("Move line up", "move_line_up"),
        item("Move line down", "move_line_down"),
        item("Join lines", "join_lines"),
        item("Select line", "select_line"),
        item("Add next match", "add_next_match"),
        item("Select all matches", "select_all_matches"),
        item("Add caret above", "add_caret_above"),
        item("Add caret below", "add_caret_below"),
        item("Insert line below", "insert_line_below"),
        item("Insert line above", "insert_line_above"),
        sep(),
        item("Indent", "indent"),
        item("Unindent", "outdent"),
        item("Toggle comment", "toggle_comment"),
        item("Toggle block comment", "toggle_block_comment"),
        sep(),
        item("Uppercase", "uppercase"),
        item("Lowercase", "lowercase"),
        item("Capitalize", "capitalize"),
        sep(),
        item("Sort lines", "sort_lines"),
        item("Sort lines descending", "sort_lines_desc"),
        item("Sort and remove duplicates", "sort_lines_unique"),
        item("Trim trailing whitespace", "trim_whitespace"),
        item("Convert indentation to spaces", "indent_to_spaces"),
        item("Convert indentation to tabs", "indent_to_tabs"),
        sep(),
        item("Complete word", "complete"),
    ];
    let view = vec![
        MenuItem::new("Side panel", "side_panel").checkable(t.side_panel),
        sep(),
        MenuItem::new("Wrap lines", "wrap").checkable(t.wrap),
        MenuItem::new("Line numbers", "line_numbers").checkable(t.line_numbers),
        MenuItem::new("Show whitespace", "whitespace").checkable(t.whitespace),
        sep(),
        item("Split right", "split_right"),
        item("Split down", "split_down"),
        item("Unsplit", "unsplit"),
        item("Next tab", "next_tab"),
        item("Previous tab", "previous_tab"),
    ];
    let search = vec![
        item("Find\u{2026}", "find"),
        item("Replace\u{2026}", "replace"),
        item("Find next", "find_next"),
        item("Find previous", "find_previous"),
        item("Find in files\u{2026}", "find_in_files"),
        sep(),
        item("Go to line\u{2026}", "goto_line"),
        item("Go to symbol\u{2026}", "goto_symbol"),
        item("Open file in folder\u{2026}", "quick_open"),
        item("Command palette\u{2026}", "palette"),
    ];
    let document = vec![
        item("Language\u{2026}", "language"),
        item("Reopen with encoding\u{2026}", "reopen_encoding"),
        item("Save with encoding\u{2026}", "save_encoding"),
        item("Indentation\u{2026}", "indentation"),
        sep(),
        MenuItem::new("LF (Unix)", format!("{EOL_PREFIX}lf")).radio(1, t.eol == Eol::Lf),
        MenuItem::new("CRLF (Windows)", format!("{EOL_PREFIX}crlf")).radio(1, t.eol == Eol::CrLf),
        MenuItem::new("CR (Classic Mac)", format!("{EOL_PREFIX}cr")).radio(1, t.eol == Eol::Cr),
        sep(),
        MenuItem::new("Read only", "read_only").checkable(t.read_only),
    ];
    rot_ui::standard_menu_bar(MenuSpec {
        close: Some("Close tab"),
        toolbar: Some(t.toolbar),
        zoom: true,
        fullscreen: true,
        file,
        edit,
        view,
        menus: vec![
            ("Search".to_string(), search),
            ("Document".to_string(), document),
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
