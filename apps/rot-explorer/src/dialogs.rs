//! Dialog specifications.

use std::cell::RefCell;
use std::rc::Rc;

use rot_ui::{
    Align, ButtonRole, DialogBody, DialogButton, DialogId, DialogSpec, Id, Label, Layout, Space, Ui,
};

use crate::fmt;
use crate::ops::{Conflict, Resolution, Side};
use crate::widgets::{Mirror, Text};

pub const CANCEL: u32 = 0;
pub const OK: u32 = 1;

// Conflict answers.
pub const REPLACE: u32 = 11;
pub const REPLACE_ALL: u32 = 12;
pub const SKIP: u32 = 13;
pub const SKIP_ALL: u32 = 14;
pub const KEEP_BOTH: u32 = 15;

/// The conflict answer a button id stands for.
pub fn answer(button: Option<u32>) -> (Resolution, bool) {
    match button {
        Some(REPLACE) => (Resolution::Replace, false),
        Some(REPLACE_ALL) => (Resolution::Replace, true),
        Some(SKIP) => (Resolution::Skip, false),
        Some(SKIP_ALL) => (Resolution::Skip, true),
        Some(KEEP_BOTH) => (Resolution::KeepBoth, false),
        _ => (Resolution::Cancel, true),
    }
}

fn describe(s: &Side) -> String {
    if s.is_dir {
        format!(
            "{} (folder), modified {}",
            s.path.display(),
            fmt::stamp(s.mtime)
        )
    } else {
        format!(
            "{} ({}), modified {}",
            s.path.display(),
            fmt::size(s.size),
            fmt::stamp(s.mtime)
        )
    }
}

pub fn conflict(c: &Conflict) -> DialogSpec {
    let name = c
        .existing
        .path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let place = c
        .existing
        .path
        .parent()
        .map_or_else(String::new, |p| p.display().to_string());
    let lines = [
        format!("\"{name}\" already exists in {place}."),
        format!("Existing: {}", describe(&c.existing)),
        format!("Incoming: {}", describe(&c.incoming)),
        "Replace deletes the existing item; Keep both gives the new one another name.".to_string(),
    ];
    DialogSpec::new(
        "Name conflict",
        DialogBody::Custom(Box::new(move |ui, body| {
            for l in lines {
                ui.add(body, Label::new(l).wrap(), Layout::default());
            }
        })),
    )
    .width(680.0)
    .button(DialogButton::new(
        CANCEL,
        "Cancel operation",
        ButtonRole::Cancel,
    ))
    .button(DialogButton::new(REPLACE, "Replace", ButtonRole::Secondary))
    .button(DialogButton::new(
        REPLACE_ALL,
        "Replace all",
        ButtonRole::Secondary,
    ))
    .button(DialogButton::new(SKIP, "Skip", ButtonRole::Secondary))
    .button(DialogButton::new(
        SKIP_ALL,
        "Skip all",
        ButtonRole::Secondary,
    ))
    .button(DialogButton::new(
        KEEP_BOTH,
        "Keep both",
        ButtonRole::Primary,
    ))
}

/// A one-line text question (rename, new folder).
pub fn ask_text(
    title: &str,
    prompt: String,
    initial: &str,
    shared: Text,
    action: &str,
) -> DialogSpec {
    if let Ok(mut s) = shared.lock() {
        *s = initial.to_string();
    }
    let initial = initial.to_string();
    DialogSpec::new(
        title,
        DialogBody::Custom(Box::new(move |ui, body| {
            ui.add(body, Label::new(prompt).wrap(), Layout::default());
            let f = ui.add(body, Mirror::new(shared, &initial), Layout::default());
            ui.set_focus(Some(f.id()));
        })),
    )
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, action, ButtonRole::Primary))
}

/// Plain information with a Close button.
pub fn notice(title: &str, lines: Vec<String>) -> DialogSpec {
    DialogSpec::new(
        title,
        DialogBody::Custom(Box::new(move |ui, body| {
            for l in lines {
                ui.add(body, Label::new(l).wrap(), Layout::default());
            }
        })),
    )
    .width(560.0)
    .button(DialogButton::new(OK, "Close", ButtonRole::Primary))
}

/// The value labels of a Properties dialog, filled when its body is built.
pub type Values = Rc<RefCell<Vec<Id<Label>>>>;

/// Name / value rows (Properties); the value labels are put in `values`.
pub fn properties(title: &str, rows: Vec<(String, String)>, values: &Values) -> DialogSpec {
    let values = values.clone();
    DialogSpec::new(
        title,
        DialogBody::Custom(Box::new(move |ui, body| {
            let grid = ui.add(
                body,
                rot_ui::Container::new(),
                Layout::grid(2).gap(Space::Sm).align(Align::Start),
            );
            for (k, v) in rows {
                ui.add(grid, Label::new(k).muted(), Layout::default());
                let l = ui.add(grid, Label::new(v).wrap(), Layout::default().max_w(420.0));
                values.borrow_mut().push(l);
            }
        })),
    )
    .width(620.0)
    .button(DialogButton::new(OK, "Close", ButtonRole::Primary))
}

/// Replace the values of an open Properties dialog (same rows, new text).
pub fn update_properties(ui: &mut Ui, id: DialogId, values: &Values, rows: Vec<(String, String)>) {
    let values = values.clone();
    ui.update_dialog(id, move |dui| {
        for (l, (_, v)) in values.borrow().iter().zip(rows) {
            if let Some(l) = dui.get_mut(*l) {
                l.set_text(v);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_map_to_answers() {
        assert_eq!(answer(Some(REPLACE_ALL)), (Resolution::Replace, true));
        assert_eq!(answer(Some(SKIP)), (Resolution::Skip, false));
        assert_eq!(answer(Some(KEEP_BOTH)), (Resolution::KeepBoth, false));
        assert_eq!(answer(None).0, Resolution::Cancel);
        assert_eq!(answer(Some(CANCEL)).0, Resolution::Cancel);
    }
}
