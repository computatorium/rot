use std::path::{Path, PathBuf};

use rot_ui::{
    Button, ButtonRole, Checkbox, DialogButton, DialogLogic, DialogSpec, Event, Finish, Id, Label,
    Layout, LogicOut, TextInput, Tone, Ui, Value, WidgetId,
};

use crate::dialogs::{CANCEL, EXT, FIND, LOWER, OK, REPLACE_WITH, START, UPPER};
use crate::rename::{self, Plan};

const PREVIEW_LINES: usize = 8;

fn text(values: &[(String, Value)], key: &str) -> String {
    values
        .iter()
        .find_map(|(k, v)| match v {
            Value::Text(t) if k == key => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn flag(values: &[(String, Value)], key: &str) -> bool {
    values
        .iter()
        .any(|(k, v)| k == key && matches!(v, Value::Bool(true)))
}

pub fn plan(values: &[(String, Value)]) -> Plan {
    Plan {
        find: text(values, FIND),
        replace: text(values, REPLACE_WITH),
        start: text(values, START).trim().parse().unwrap_or(1),
        lower: flag(values, LOWER),
        upper: flag(values, UPPER),
        extension: flag(values, EXT),
    }
}

fn name(p: &Path) -> String {
    p.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

fn preview(p: &Plan, paths: &[PathBuf]) -> String {
    match rename::pairs(p, paths) {
        Err(why) => why,
        Ok(pairs) if pairs.is_empty() => "No names would change.".to_string(),
        Ok(pairs) => {
            let mut lines: Vec<String> = pairs
                .iter()
                .take(PREVIEW_LINES)
                .map(|(from, to)| format!("{}  →  {}", name(from), name(to)))
                .collect();
            if pairs.len() > PREVIEW_LINES {
                lines.push(format!("… and {} more", pairs.len() - PREVIEW_LINES));
            }
            lines.join("\n")
        }
    }
}

struct Logic {
    paths: Vec<PathBuf>,
    preview: Option<Id<Label>>,
}

impl DialogLogic for Logic {
    fn build(&mut self, ui: &mut Ui, body: WidgetId, _primary: Option<Id<Button>>) {
        ui.add(
            body,
            Label::new(format!(
                "Rename {} items. Use # in the replacement for a number, and ### for 001. Leave Find empty to name every item from the replacement.",
                self.paths.len()
            ))
            .wrap(true),
            Layout::default(),
        );
        for (key, label, value) in [
            (FIND, "Find", ""),
            (REPLACE_WITH, "Replace with", ""),
            (START, "Number from", "1"),
        ] {
            ui.add(body, Label::new(label), Layout::default());
            let mut t = TextInput::new();
            t.set_value(value);
            let id = ui.add(body, t, Layout::default());
            ui.set_name(id, key);
        }
        for (key, label) in [
            (LOWER, "Lower case"),
            (UPPER, "Upper case"),
            (EXT, "Include the extension"),
        ] {
            let id = ui.add(body, Checkbox::new(label, false), Layout::default());
            ui.set_name(id, key);
        }
        ui.add(
            body,
            Label::new("Preview").tone(Tone::Muted),
            Layout::default(),
        );
        let shown = preview(&Plan::default(), &self.paths);
        self.preview = Some(ui.add(body, Label::new(shown).wrap(true), Layout::default()));
    }

    fn event(&mut self, ui: &mut Ui, e: &Event) -> LogicOut {
        if !matches!(e, Event::Changed(_) | Event::Toggled(..)) {
            return LogicOut::Pass;
        }
        let Some(label) = self.preview else {
            return LogicOut::Pass;
        };
        let shown = preview(&plan(&ui.form_values()), &self.paths);
        ui.update(label, |l| l.set_text(shown));
        LogicOut::Handled
    }

    fn finish(&mut self, _ui: &mut Ui, _button: u32) -> Finish {
        Finish::Close(Vec::new())
    }
}

pub fn dialog(paths: Vec<PathBuf>) -> DialogSpec {
    DialogSpec::with_logic(
        "Rename several",
        Box::new(Logic {
            paths,
            preview: None,
        }),
    )
    .button(DialogButton::new(CANCEL, "Cancel", ButtonRole::Cancel))
    .button(DialogButton::new(OK, "Rename", ButtonRole::Primary))
}
