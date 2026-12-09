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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::audio::Stream;

    fn dev(id: u32, label: &str, pct: u16) -> Device {
        Device {
            id,
            name: format!("n{id}"),
            label: label.into(),
            percent: pct,
            muted: false,
        }
    }

    #[test]
    fn default_device_is_selected_and_its_volume_shown() {
        let a = AudioState {
            sinks: vec![dev(1, "Speakers", 40), dev(2, "Headphones", 70)],
            sources: vec![],
            streams: vec![Stream {
                id: 9,
                app: "Firefox".into(),
                title: "Video".into(),
                capture: false,
                percent: 100,
                muted: true,
            }],
            default_sink: Some(2),
            default_source: None,
        };
        let p = page(&Feed::Up(a));
        let out = &p.groups[0].items;
        assert!(matches!(
            &out[0].kind,
            Kind::Pick {
                selected: Some(1),
                ..
            }
        ));
        assert!(matches!(
            &out[1].kind,
            Kind::Level { value, op: Op::AudioVolume { id: 2, .. }, .. } if *value == 70.0
        ));
        assert!(matches!(&p.groups[1].items[0].kind, Kind::Value(_)));
        let apps = &p.groups[2].items;
        assert_eq!(apps[0].label, "Firefox");
        assert!(matches!(&apps[1].kind, Kind::Flip { on: true, .. }));
    }

    #[test]
    fn missing_backend_is_one_line() {
        let p = page(&Feed::Down("pw-dump is not installed".into()));
        assert_eq!(p.groups.len(), 1);
        assert!(matches!(&p.groups[0].items[0].kind, Kind::Value(v) if v.contains("pw-dump")));
    }
}
