use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};
use rot_desktop::audio::{AudioState, Device};
use rot_ui::prefs::controls::NumberSpec;

pub const ID: &str = "sound";

use rot_desktop::audio::MAX_PERCENT;
const DEFAULT_PERCENT: u16 = 100;
const LEVEL_STEP: f64 = 5.0;

fn level(id: String, label: &str, percent: u16, op: Op) -> Item {
    Item::new(
        id,
        label,
        Kind::Level {
            spec: NumberSpec::level(0.0, f64::from(MAX_PERCENT), LEVEL_STEP, 0, " %", true),
            value: f64::from(percent),
            op,
        },
    )
}

fn volume(id: String, label: &str, device: u32, percent: u16) -> Item {
    level(
        id,
        label,
        percent,
        Op::AudioVolume {
            id: device,
            percent: f64::from(percent),
        },
    )
    .fallback(
        Op::AudioVolume {
            id: device,
            percent: f64::from(DEFAULT_PERCENT),
        },
        format!("{DEFAULT_PERCENT} %"),
        percent != DEFAULT_PERCENT,
    )
}

fn mute(id: String, device: u32, on: bool) -> Item {
    Item::new(
        id,
        "Mute",
        Kind::Flip {
            on,
            op: Op::AudioMute { id: device, on },
        },
    )
    .fallback(
        Op::AudioMute {
            id: device,
            on: false,
        },
        "off",
        on,
    )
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
            volume(format!("sound.{prefix}.volume"), "Volume", d.id, d.percent)
                .keywords(["loudness", "level"]),
        );
        items.push(mute(format!("sound.{prefix}.mute"), d.id, d.muted));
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
                    volume(
                        format!("sound.stream.{}.volume", s.id),
                        &s.app,
                        s.id,
                        s.percent,
                    )
                    .describe(what),
                );
                apps.push(mute(format!("sound.stream.{}.mute", s.id), s.id, s.muted));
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
