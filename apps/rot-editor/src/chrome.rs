use crate::cmd::Command;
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
    let item = |label: &str, cmd: Command| MenuItem::new(label, cmd);
    let sep = MenuItem::separator;
    let file = vec![
        item("New", Command::New),
        item("Open\u{2026}", Command::Open),
        recent_item(recent),
        item("Open folder\u{2026}", Command::OpenFolder),
        item("Reopen closed tab", Command::ReopenClosed),
        sep(),
        item("Save", Command::Save),
        item("Save as\u{2026}", Command::SaveAs),
        item("Print\u{2026}", Command::Print),
        item("Save all", Command::SaveAll),
        item("Reload", Command::Reload),
        sep(),
        item("Close other tabs", Command::CloseOthers),
        item("Close all tabs", Command::CloseAll),
    ];
    let edit = vec![
        item("Undo", Command::Undo),
        item("Redo", Command::Redo),
        sep(),
        item("Cut", Command::Cut),
        item("Copy", Command::Copy),
        item("Paste", Command::Paste),
        item("Select all", Command::SelectAll),
        sep(),
        item("Duplicate line", Command::DuplicateLine),
        item("Delete line", Command::DeleteLine),
        item("Move line up", Command::MoveLineUp),
        item("Move line down", Command::MoveLineDown),
        item("Join lines", Command::JoinLines),
        item("Select line", Command::SelectLine),
        item("Add next match", Command::AddNextMatch),
        item("Select all matches", Command::SelectAllMatches),
        item("Add caret above", Command::AddCaretAbove),
        item("Add caret below", Command::AddCaretBelow),
        item("Insert line below", Command::InsertLineBelow),
        item("Insert line above", Command::InsertLineAbove),
        sep(),
        item("Indent", Command::Indent),
        item("Unindent", Command::Outdent),
        item("Toggle comment", Command::ToggleComment),
        item("Toggle block comment", Command::ToggleBlockComment),
        sep(),
        item("Uppercase", Command::Uppercase),
        item("Lowercase", Command::Lowercase),
        item("Capitalize", Command::Capitalize),
        sep(),
        item("Sort lines", Command::SortLines),
        item("Sort lines descending", Command::SortLinesDesc),
        item("Sort and remove duplicates", Command::SortLinesUnique),
        item("Trim trailing whitespace", Command::TrimWhitespace),
        item("Convert indentation to spaces", Command::IndentToSpaces),
        item("Convert indentation to tabs", Command::IndentToTabs),
        sep(),
        item("Complete word", Command::Complete),
    ];
    let view = vec![
        MenuItem::new("Side panel", Command::SidePanel).checkable(t.side_panel),
        sep(),
        MenuItem::new("Wrap lines", Command::Wrap).checkable(t.wrap),
        MenuItem::new("Line numbers", Command::LineNumbers).checkable(t.line_numbers),
        MenuItem::new("Show whitespace", Command::Whitespace).checkable(t.whitespace),
        sep(),
        item("Split right", Command::SplitRight),
        item("Split down", Command::SplitDown),
        item("Unsplit", Command::Unsplit),
        item("Next tab", Command::NextTab),
        item("Previous tab", Command::PreviousTab),
    ];
    let search = vec![
        item("Find\u{2026}", Command::Find),
        item("Replace\u{2026}", Command::Replace),
        item("Find next", Command::FindNext),
        item("Find previous", Command::FindPrevious),
        item("Find in files\u{2026}", Command::FindInFiles),
        sep(),
        item("Go to line\u{2026}", Command::GotoLine),
        item("Go to symbol\u{2026}", Command::GotoSymbol),
        item("Open file in folder\u{2026}", Command::QuickOpen),
        item("Command palette\u{2026}", Command::Palette),
    ];
    let document = vec![
        item("Language\u{2026}", Command::Language),
        item("Reopen with encoding\u{2026}", Command::ReopenEncoding),
        item("Save with encoding\u{2026}", Command::SaveEncoding),
        item("Indentation\u{2026}", Command::Indentation),
        sep(),
        MenuItem::new("LF (Unix)", format!("{EOL_PREFIX}lf")).radio(1, t.eol == Eol::Lf),
        MenuItem::new("CRLF (Windows)", format!("{EOL_PREFIX}crlf")).radio(1, t.eol == Eol::CrLf),
        MenuItem::new("CR (Classic Mac)", format!("{EOL_PREFIX}cr")).radio(1, t.eol == Eol::Cr),
        sep(),
        MenuItem::new("Read only", Command::ReadOnly).checkable(t.read_only),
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
        ToolItem::new(Command::New, "New").icon("document-new"),
        ToolItem::new(Command::Open, "Open").icon("document-open"),
        ToolItem::new(Command::Save, "Save")
            .icon("document-save")
            .enabled(modified),
        ToolItem::separator(),
        ToolItem::new(Command::Undo, "Undo")
            .icon("edit-undo")
            .enabled(can_undo),
        ToolItem::new(Command::Redo, "Redo")
            .icon("edit-redo")
            .enabled(can_redo),
        ToolItem::separator(),
        ToolItem::new(Command::Find, "Find").icon("edit-find"),
    ]
}
