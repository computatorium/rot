use rot_ui::{ButtonStyle, Tone};

use super::rows::{Input, Key, Row};
use super::{Act, Cx};

#[derive(Default)]
pub struct View;

impl View {
    pub fn rows(&self, cx: &Cx<'_>) -> Vec<Row> {
        let mut rows = vec![Row::Heading("Bluetooth".into())];
        let state = cx.model.bluetooth.as_ref();
        match state.and_then(|s| s.adapter.as_ref()) {
            None => rows.push(Row::Note("No Bluetooth adapter.".into(), Tone::Muted)),
            Some(a) => {
                rows.push(Row::Switch(Key::BtPower, "Bluetooth".into(), a.powered));
                let paired: Vec<_> = state
                    .map(|s| s.devices.iter().filter(|d| d.paired).collect())
                    .unwrap_or_default();
                if a.powered && paired.is_empty() {
                    rows.push(Row::Note(
                        "No paired devices. Pair new ones in Bluetooth settings.".into(),
                        Tone::Muted,
                    ));
                }
                for d in paired.into_iter().filter(|_| a.powered) {
                    let mut detail = d.category().to_string();
                    if let Some(b) = d.battery {
                        detail = format!("{detail} \u{b7} {b}%");
                    }
                    if d.connected {
                        detail = format!("{detail} \u{b7} connected");
                    }
                    rows.push(Row::Item {
                        key: Some(Key::BtDevice(d.path.clone())),
                        label: d.name.clone(),
                        detail,
                        action: if d.connected { "Disconnect" } else { "Connect" }.into(),
                    });
                }
            }
        }
        if let Some(p) = &cx.problem {
            rows.push(Row::Note(p.clone(), Tone::Urgent));
        }
        rows.push(Row::Buttons(vec![(
            Key::Settings("bluetooth"),
            "Bluetooth settings".into(),
            ButtonStyle::Standard,
        )]));
        rows
    }

    pub fn input(&mut self, cx: &Cx<'_>, key: Key, input: Input) -> Option<Act> {
        let s = cx.model.bluetooth.as_ref()?;
        match (key, input) {
            (Key::BtPower, Input::Toggle(on)) => Some(Act::BtPower {
                adapter: s.adapter.as_ref()?.path.clone(),
                on,
            }),
            (Key::BtDevice(path), Input::Click) => {
                let d = s.devices.iter().find(|d| d.path == path)?;
                Some(Act::BtLink {
                    device: path,
                    on: !d.connected,
                })
            }
            (Key::Settings(page), _) => Some(Act::Settings(page)),
            _ => None,
        }
    }
}
