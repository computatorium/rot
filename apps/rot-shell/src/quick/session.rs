use rot_desktop::session::{Blocker, Leave};
use rot_ui::{ButtonStyle, Tone};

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

fn blocked(list: &[Blocker]) -> Vec<Row> {
    list.iter()
        .map(|b| {
            let tone = if b.hard { Tone::Urgent } else { Tone::Warning };
            let text = if b.why.is_empty() {
                format!("{} is holding this off.", b.who)
            } else {
                format!("{} is holding this off: {}", b.who, b.why)
            };
            Row::Note(text, tone)
        })
        .collect()
}

impl View {
    pub fn rows(&self, cx: &Cx<'_>) -> Vec<Row> {
        let mut rows = vec![Row::Heading("Session".into())];
        let Some(what) = self.asking else {
            rows.extend(
                Leave::ALL
                    .into_iter()
                    .map(|l| Row::Action(Key::Leave(l), l.label().into(), l.icon())),
            );
            return rows;
        };
        let cancel = (Key::Back, "Cancel".to_string(), ButtonStyle::Standard);
        let Some((_, list)) = cx.detail.blockers.as_ref().filter(|(l, _)| *l == what) else {
            rows.push(Row::Note(
                "Checking what is running\u{2026}".into(),
                Tone::Muted,
            ));
            rows.push(Row::Buttons(vec![cancel]));
            return rows;
        };
        rows.push(Row::Note(question(what, cx.windows), Tone::Normal));
        rows.extend(blocked(list));
        let label = if list.is_empty() {
            what.label().to_string()
        } else {
            format!("{} anyway", what.label())
        };
        let mut buttons = vec![cancel];
        if !list.iter().any(|b| b.hard) {
            buttons.push((Key::Confirm, label, ButtonStyle::Destructive));
        }
        rows.push(Row::Buttons(buttons));
        rows
    }

    pub fn input(&mut self, key: Key, _input: Input) -> Option<Act> {
        match key {
            Key::Leave(what) if what.loses_work() => {
                self.asking = Some(what);
                Some(Act::CheckLeave(what))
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
