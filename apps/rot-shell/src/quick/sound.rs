use rot_desktop::audio::{AudioState, MAX_PERCENT};
use rot_ui::{ButtonStyle, Tone};

use super::rows::{Input, Key, Row};
use super::{Act, Cx, Live};

#[derive(Default)]
pub struct View;

fn max() -> f64 {
    f64::from(MAX_PERCENT)
}

impl View {
    pub fn rows(&self, cx: &Cx<'_>) -> Vec<Row> {
        let mut rows = vec![Row::Heading("Sound".into())];
        match &cx.detail.audio {
            Live::Waiting => rows.push(Row::Note(
                "Reading the sound server\u{2026}".into(),
                Tone::Muted,
            )),
            Live::Gone => rows.push(Row::Note(
                cx.problem
                    .clone()
                    .unwrap_or_else(|| "The sound server is not running.".into()),
                Tone::Muted,
            )),
            Live::Ready(a) => {
                let sink = a.sinks.iter().find(|d| Some(d.id) == a.default_sink);
                if let Some(d) = sink {
                    rows.push(Row::Slider(
                        Key::OutputVolume,
                        "Volume".into(),
                        f64::from(d.percent),
                        max(),
                    ));
                }
                if a.sinks.len() > 1 {
                    let labels = a.sinks.iter().map(|d| d.label.clone()).collect();
                    let at = a.sinks.iter().position(|d| Some(d.id) == a.default_sink);
                    rows.push(Row::Choice(Key::Output, "Output".into(), labels, at));
                }
                if let Some(s) = a.sources.iter().find(|d| Some(d.id) == a.default_source) {
                    rows.push(Row::Switch(Key::MicMute, "Microphone".into(), !s.muted));
                }
                let apps: Vec<_> = a.streams.iter().filter(|s| !s.capture).collect();
                if !apps.is_empty() {
                    rows.push(Row::Section("Apps".into()));
                }
                for s in apps {
                    let name = if s.app.is_empty() { &s.title } else { &s.app };
                    rows.push(Row::Slider(
                        Key::Stream(s.id),
                        name.clone(),
                        f64::from(s.percent),
                        max(),
                    ));
                }
                if let Some(p) = &cx.problem {
                    rows.push(Row::Note(p.clone(), Tone::Urgent));
                }
            }
        }
        rows.push(Row::Buttons(vec![(
            Key::Settings("sound"),
            "Sound settings".into(),
            ButtonStyle::Standard,
        )]));
        rows
    }

    pub fn input(&mut self, cx: &Cx<'_>, key: Key, input: Input) -> Option<Act> {
        let a: &AudioState = cx.detail.audio.ready()?;
        match (key, input) {
            (Key::OutputVolume, Input::Value(v)) => Some(Act::Volume {
                id: a.default_sink?,
                percent: v,
            }),
            (Key::Stream(id), Input::Value(v)) => Some(Act::Volume { id, percent: v }),
            (Key::Output, Input::Pick(i)) => a.sinks.get(i).map(|d| Act::DefaultSink(d.id)),
            (Key::MicMute, Input::Toggle(on)) => Some(Act::Mute {
                id: a.default_source?,
                on: !on,
            }),
            (Key::Settings(page), _) => Some(Act::Settings(page)),
            _ => None,
        }
    }
}
