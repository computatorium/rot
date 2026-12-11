use rot_desktop::session::Leave;
use rot_ui::ButtonStyle;

use super::rows::{Input, Key, Row};
use super::{Act, Cx};

#[derive(Default)]
pub struct View {
    asking: Option<Leave>,
}

fn question(what: Leave, windows: Option<usize>) -> String {
    let open = match windows {
        Some(0) => "No windows are open.".to_string(),
        Some(1) => "1 window is open; unsaved work in it will be lost.".to_string(),
        Some(n) => format!("{n} windows are open; unsaved work in them will be lost."),
        None => "Open apps will close; unsaved work in them will be lost.".to_string(),
    };
    format!("{}? {open}", what.label())
}

impl View {
    pub fn rows(&self, cx: &Cx<'_>) -> Vec<Row> {
        let mut rows = vec![Row::Heading("Session".into())];
        match self.asking {
            Some(what) => {
                rows.push(Row::Note(question(what, cx.windows), rot_ui::Tone::Normal));
                rows.push(Row::Buttons(vec![
                    (Key::Back, "Cancel".into(), ButtonStyle::Standard),
                    (Key::Confirm, what.label().into(), ButtonStyle::Destructive),
                ]));
            }
            None => rows.extend(
                Leave::ALL
                    .into_iter()
                    .map(|l| Row::Action(Key::Leave(l), l.label().into(), l.icon())),
            ),
        }
        rows
    }

    pub fn input(&mut self, key: Key, _input: Input) -> Option<Act> {
        match key {
            Key::Leave(what) if what.loses_work() => {
                self.asking = Some(what);
                None
            }
            Key::Leave(what) => Some(Act::Leave(what)),
            Key::Confirm => self.asking.map(Act::Leave),
            Key::Back => {
                self.asking = None;
                None
            }
            _ => None,
        }
    }
}
