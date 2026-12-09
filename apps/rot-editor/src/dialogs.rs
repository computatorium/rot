use rot_ui::{
    Align, ButtonRole, ComboBox, DialogBody, DialogButton, DialogSpec, DialogWidth, FindOpts,
    Label, Layout, SpinBox, Switch,
};

use crate::config::Config;

pub const CANCEL: u32 = 0;
pub const OK: u32 = 1;
pub const DISCARD: u32 = 2;

pub const BOOLS: &[(&str, &str)] = &[
    ("wrap", "Wrap long lines"),
    ("line_numbers", "Show line numbers"),
    ("highlight_line", "Highlight the current line"),
    ("show_whitespace", "Show whitespace"),
    ("insert_spaces", "Insert spaces instead of tabs"),
    ("auto_indent", "Indent new lines automatically"),
    ("auto_close_brackets", "Close brackets and quotes"),
    (
        "trim_trailing_whitespace",
        "Trim trailing whitespace on save",
    ),
    ("final_newline", "End files with a newline on save"),
    ("use_editorconfig", "Follow .editorconfig files"),
    ("restore_session", "Reopen files at startup"),
    ("toolbar", "Show the toolbar"),
    (
        "reload_unmodified",
        "Reload unchanged files that change on disk",
    ),
];

pub const NUMS: &[(&str, &str, f64, f64)] = &[
    ("tab_width", "Tab width", 1.0, 16.0),
    ("margin", "Right margin column (0 is off)", 0.0, 1000.0),
    ("max_file_mb", "Largest file to open (MB)", 1.0, 4096.0),
    (
        "highlight_max_kb",
        "Largest file to colour (KB)",
        0.0,
        1_048_576.0,
    ),
];

pub fn bool_value(c: &Config, key: &str) -> bool {
    let e = &c.editor;
    match key {
        "wrap" => e.wrap,
        "line_numbers" => e.line_numbers,
        "highlight_line" => e.highlight_line,
        "show_whitespace" => e.show_whitespace,
        "insert_spaces" => e.insert_spaces,
        "auto_indent" => e.auto_indent,
        "auto_close_brackets" => e.auto_close_brackets,
        "trim_trailing_whitespace" => e.trim_trailing_whitespace,
        "final_newline" => e.final_newline,
        "use_editorconfig" => e.use_editorconfig,
        "restore_session" => e.restore_session,
        "toolbar" => e.toolbar,
        "reload_unmodified" => e.reload_unmodified,
        _ => false,
    }
}

pub fn num_value(c: &Config, key: &str) -> f64 {
    let e = &c.editor;
    match key {
        "tab_width" => f64::from(e.tab_width),
        "margin" => f64::from(e.margin),
        "max_file_mb" => f64::from(e.max_file_mb),
        "highlight_max_kb" => f64::from(e.highlight_max_kb),
        _ => 0.0,
    }
}

pub fn unsaved(names: Vec<String>) -> DialogSpec {
    let summary = if names.len() == 1 {
        "This file has changes that are not saved."
    } else {
        "These files have changes that are not saved."
    };
    DialogSpec::new(
        "Save changes?",
        DialogBody::Custom(Box::new(move |ui, body| {
            ui.add(body, Label::new(summary).wrap(true), Layout::default());
            for n in names {
                ui.add(
                    body,
                    Label::new(format!("\u{2022} {n}")).wrap(true),
                    Layout::default(),
                );
            }
        })),
    )
    .button(DialogButton::new(DISCARD, "Discard", ButtonRole::Secondary))
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Save", ButtonRole::Primary))
}

pub fn goto(current: &str) -> DialogSpec {
    DialogSpec::new(
        "Go to line",
        DialogBody::Text("Enter a line number, or line:column.".into()),
    )
    .width(DialogWidth::Narrow)
    .text_field_selected("line", "Line", current, 0..current.len())
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Go", ButtonRole::Primary))
}

pub fn choice(title: &str, label: &str, items: Vec<String>, selected: Option<usize>) -> DialogSpec {
    let label = label.to_string();
    DialogSpec::new(
        title,
        DialogBody::Custom(Box::new(move |ui, body| {
            ui.add(body, Label::new(label), Layout::default());
            let id = ui.add(body, ComboBox::new(items, selected), Layout::default());
            ui.set_name(id, "choice");
            ui.set_focus(Some(id.id()));
        })),
    )
    .width(DialogWidth::Narrow)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Apply", ButtonRole::Primary))
}

pub fn indentation(spaces: bool, width: u8) -> DialogSpec {
    DialogSpec::new(
        "Indentation",
        DialogBody::Custom(Box::new(move |ui, body| {
            ui.add(body, Label::new("Indent with"), Layout::default());
            let kind = ui.add(
                body,
                ComboBox::new(["Spaces", "Tabs"], Some(usize::from(!spaces))),
                Layout::default(),
            );
            ui.set_name(kind, "kind");
            ui.add(body, Label::new("Width"), Layout::default());
            let w = ui.add(
                body,
                SpinBox::new(1.0, 16.0, f64::from(width)).step(1.0),
                Layout::default().align_self(Align::Start),
            );
            ui.set_name(w, "width");
        })),
    )
    .width(DialogWidth::Narrow)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Apply", ButtonRole::Primary))
}

pub fn find_in_files(query: &str, folder: &str, globs: &str, o: FindOpts) -> DialogSpec {
    DialogSpec::new("Find in files", DialogBody::Text(String::new()))
        .text_field_selected("query", "Find", query, 0..query.len())
        .text_field("folder", "In folder", folder)
        .text_field("globs", "File names (for example *.rs, *.toml)", globs)
        .check_field("case", "Match case", o.case)
        .check_field("word", "Whole words", o.word)
        .check_field("regex", "Regular expression", o.regex)
        .width(DialogWidth::Wide)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Search", ButtonRole::Primary))
}

pub fn prefs(c: &Config) -> DialogSpec {
    let c = c.clone();
    DialogSpec::new(
        "Editor preferences",
        DialogBody::Custom(Box::new(move |ui, body| {
            for (key, label) in BOOLS {
                let id = ui.add(
                    body,
                    Switch::new(*label, bool_value(&c, key)),
                    Layout::default(),
                );
                ui.set_name(id, *key);
            }
            for (key, label, lo, hi) in NUMS {
                ui.add(body, Label::new(*label), Layout::default());
                let id = ui.add(
                    body,
                    SpinBox::new(*lo, *hi, num_value(&c, key)).step(1.0),
                    Layout::default().align_self(Align::Start),
                );
                ui.set_name(id, *key);
            }
            ui.add(
                body,
                Label::new(
                    "Per-language settings and key bindings live in ~/.config/rot/editor.toml.",
                )
                .wrap(true),
                Layout::default(),
            );
        })),
    )
    .width(DialogWidth::Wide)
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Save", ButtonRole::Primary))
}
