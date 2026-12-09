//! Sound: output and input devices (choose the default, volume, mute) and
//! the volume of every application stream. State comes from `pw-dump` and
//! `wpctl`, live through `pactl subscribe` (see backends/audio.rs).

use crate::backends::audio::{AudioState, Device};
use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "sound";

/// Highest volume the sliders offer (`wpctl` is limited to 150 % too).
pub const MAX_PERCENT: f64 = 150.0;

fn level(id: String, label: &str, percent: u16, op: Op) -> Item {
    Item::new(
        id,
        label,
        Kind::Level {
            min: 0.0,
            max: MAX_PERCENT,
            step: 5.0,
            decimals: 0,
            value: f64::from(percent),
            suffix: " %",
            op,
        },
    )
}

fn mute(id: String, on: bool, op: Op) -> Item {
    Item::new(id, "Mute", Kind::Flip { on, op })
}

fn device_group(
    title: &str,
    pick_label: &str,
    prefix: &str,
    devices: &[Device],
    default: Option<u32>,
    none: &str,
) -> Group {
    if devices.is_empty() {
        return Group::new(
            title,
            vec![Item::new(
                format!("sound.{prefix}.none"),
                pick_label,
                Kind::Value(none.into()),
            )],
        );
    }
    let mut items = vec![
        Item::new(
            format!("sound.{prefix}.device"),
            pick_label,
            Kind::Pick {
                options: devices.iter().map(|d| d.label.clone()).collect(),
                selected: devices.iter().position(|d| Some(d.id) == default),
                radio: false,
                ops: devices
                    .iter()
                    .map(|d| Op::AudioDefault { id: d.id })
                    .collect(),
            },
        )
        .keywords(["default", "speakers", "headphones", "microphone"]),
    ];
    if let Some(d) = devices.iter().find(|d| Some(d.id) == default) {
        items.push(
            level(
                format!("sound.{prefix}.volume"),
                "Volume",
                d.percent,
                Op::AudioVolume {
                    id: d.id,
                    percent: f64::from(d.percent),
                },
            )
            .keywords(["loudness", "level"]),
        );
        items.push(mute(
            format!("sound.{prefix}.mute"),
            d.muted,
            Op::AudioMute {
                id: d.id,
                on: d.muted,
            },
        ));
    }
    Group::new(title, items)
}

pub fn page(feed: &Feed<AudioState>) -> Page {
    let groups = match feed {
        Feed::Loading => vec![Group::new(
            "Sound",
            vec![Item::new(
                "sound.status",
                "Sound",
                Kind::Value("Asking PipeWire\u{2026}".into()),
            )],
        )],
        Feed::Down(e) => vec![Group::new(
            "Sound",
            vec![Item::new("sound.status", "Sound", Kind::Value(e.clone()))],
        )],
        Feed::Up(a) => {
            let mut g = vec![
                device_group(
                    "Output",
                    "Output device",
                    "out",
                    &a.sinks,
                    a.default_sink,
                    "No output devices",
                ),
                device_group(
                    "Input",
                    "Input device",
                    "in",
                    &a.sources,
                    a.default_source,
                    "No input devices",
                ),
            ];
            let mut apps = Vec::new();
            for s in &a.streams {
                let what = match (s.capture, s.title.is_empty()) {
                    (true, true) => "Recording".to_string(),
                    (true, false) => format!("Recording: {}", s.title),
                    (false, true) => String::new(),
                    (false, false) => s.title.clone(),
                };
                apps.push(
                    level(
                        format!("sound.stream.{}.volume", s.id),
                        &s.app,
                        s.percent,
                        Op::AudioVolume {
                            id: s.id,
                            percent: f64::from(s.percent),
                        },
                    )
                    .describe(what),
                );
                apps.push(mute(
                    format!("sound.stream.{}.mute", s.id),
                    s.muted,
                    Op::AudioMute {
                        id: s.id,
                        on: s.muted,
                    },
                ));
            }
            if apps.is_empty() {
                apps.push(Item::new(
                    "sound.stream.none",
                    "Applications",
                    Kind::Value("No application is playing or recording".into()),
                ));
            }
            g.push(Group::new("Applications", apps));
            g
        }
    };
    Page {
        id: ID,
        title: "Sound",
        keywords: &["audio", "volume", "speaker", "microphone", "pipewire"],
        groups,
    }
}

