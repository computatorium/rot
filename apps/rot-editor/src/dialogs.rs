use rot_core::schema::{PathKind, Ty};
use rot_ui::{
    Align, ButtonRole, ComboBox, DialogBody, DialogButton, DialogSpec, DialogWidth, FindOpts,
    Label, Layout, SpinBox,
};

pub const CANCEL: u32 = 0;
pub const OK: u32 = 1;
pub const DISCARD: u32 = 2;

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
        .pick_field(
            "folder",
            "In folder",
            Ty::Path {
                kind: PathKind::Dir,
                extensions: Vec::new(),
                unset: None,
            },
            folder,
        )
        .text_field("globs", "File names (for example *.rs, *.toml)", globs)
        .check_field("case", "Match case", o.case)
        .check_field("word", "Whole words", o.word)
        .check_field("regex", "Regular expression", o.regex)
        .width(DialogWidth::Wide)
        .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
        .button(DialogButton::new(OK, "Search", ButtonRole::Primary))
}
