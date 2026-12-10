use rot_core::schema::Schema;

use crate::TextRole;
use crate::dialog::{ButtonRole, DialogBody, DialogButton, DialogSpec, DialogWidth};
use crate::form::{detail_grid, detail_row};
use crate::layout::Layout;
use crate::shortcut::Shortcuts;
use crate::widgets::{Label, MenuBar};
use crate::{Span, Tone};

type Section = (String, Vec<(String, String)>);

fn sections(bar: &MenuBar, schema: &Schema, keys: &Shortcuts) -> Vec<Section> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<Section> = Vec::new();
    for (title, items) in bar.sections() {
        let rows: Vec<(String, String)> = items
            .into_iter()
            .filter_map(|(label, command)| {
                let chords = keys.chords_for(&command);
                if chords.is_empty() || seen.contains(&command) {
                    return None;
                }
                seen.push(command);
                Some((label, chords.join(", ")))
            })
            .collect();
        if !rows.is_empty() {
            out.push((title, rows));
        }
    }
    let rest: Vec<(String, String)> = schema
        .commands()
        .iter()
        .filter(|c| !seen.contains(&c.name))
        .filter_map(|c| {
            let chords = keys.chords_for(&c.name);
            (!chords.is_empty()).then(|| (c.label.clone(), chords.join(", ")))
        })
        .collect();
    if !rest.is_empty() {
        out.push(("Other".to_string(), rest));
    }
    out
}

pub fn shortcuts_dialog(app: &str, bar: &MenuBar, schema: &Schema, keys: &Shortcuts) -> DialogSpec {
    let sections = sections(bar, schema, keys);
    DialogSpec::new(
        format!("{app} keyboard shortcuts"),
        DialogBody::Custom(Box::new(move |ui, body| {
            let strong = ui.theme().role_style(TextRole::Strong).clone();
            for (title, rows) in sections {
                ui.add(
                    body,
                    Label::new(title.clone())
                        .spans(vec![Span::new(0..title.len()).weight(strong.weight)]),
                    Layout::default(),
                );
                let grid = detail_grid(ui, body);
                for (label, chord) in rows {
                    let row = detail_row(ui, grid);
                    ui.add(row.label, Label::new(label), Layout::default());
                    ui.add(
                        row.value,
                        Label::new(chord).tone(Tone::Muted),
                        Layout::default(),
                    );
                }
            }
        })),
    )
    .width(DialogWidth::Normal)
    .modal(false)
    .button(DialogButton::new(0, "Close", ButtonRole::Cancel))
}
