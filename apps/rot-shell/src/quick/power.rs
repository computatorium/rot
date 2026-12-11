use rot_desktop::power::{battery_text, profile_label};
use rot_ui::{ButtonStyle, Tone};

use super::rows::{Input, Key, Row};
use super::{Act, Cx};

#[derive(Default)]
pub struct View;

impl View {
    pub fn rows(&self, cx: &Cx<'_>) -> Vec<Row> {
        let mut rows = vec![Row::Heading("Power".into())];
        let m = cx.model;
        if let Some(b) = &m.battery {
            rows.push(Row::Item {
                key: None,
                label: "Battery".into(),
                detail: battery_text(b),
                action: String::new(),
            });
        }
        if let Some(limit) = cx.detail.charge_limit {
            rows.push(Row::Item {
                key: None,
                label: "Charge limit".into(),
                detail: if limit >= rot_core::charge::MAX {
                    "Off, charges fully".into()
                } else {
                    format!("Stops charging at {limit}%")
                },
                action: String::new(),
            });
        }
        match cx.detail.profiles.ready() {
            Some(p) if !p.available.is_empty() => {
                let labels = p.available.iter().map(|n| profile_label(n)).collect();
                let at = p.available.iter().position(|n| *n == p.active);
                rows.push(Row::Choice(Key::Profile, "Mode".into(), labels, at));
                if let Some(why) = &p.degraded {
                    rows.push(Row::Note(
                        format!("Performance is limited: {why}."),
                        Tone::Muted,
                    ));
                }
            }
            _ => {}
        }
        if let Some(b) = &m.brightness {
            rows.push(Row::Slider(
                Key::Brightness,
                "Brightness".into(),
                f64::from(b.percent()),
                100.0,
            ));
        }
        if let Some(p) = &cx.problem {
            rows.push(Row::Note(p.clone(), Tone::Urgent));
        }
        rows.push(Row::Buttons(vec![(
            Key::Settings("power"),
            "Power settings".into(),
            ButtonStyle::Standard,
        )]));
        rows
    }

    pub fn input(&mut self, cx: &Cx<'_>, key: Key, input: Input) -> Option<Act> {
        match (key, input) {
            (Key::Profile, Input::Pick(i)) => {
                let p = cx.detail.profiles.ready()?;
                p.available.get(i).cloned().map(Act::Profile)
            }
            (Key::Brightness, Input::Value(v)) => Some(Act::Brightness(
                rot_base::round_step(v, 1.0).clamp(0.0, 100.0) as u8,
            )),
            (Key::Settings(page), _) => Some(Act::Settings(page)),
            _ => None,
        }
    }
}
