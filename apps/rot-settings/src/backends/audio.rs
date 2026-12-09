//! Sound: `pw-dump` JSON for discovery (devices, streams, defaults),
//! `wpctl` for volume and for every action. `wpctl status` is a text table
//! meant for people and changes between versions, so it is never parsed.
//! Live updates come from the `pactl subscribe` supervisor shared with the
//! shell's volume module.

use std::sync::mpsc;
use std::thread;

use rot_desktop::audio::{event_kind, get_volume};
use rot_desktop::backend::supervise_pactl;
use rot_sys::cancel::CancelToken;
use rot_sys::process::Cmd;
use rot_ui::Waker;
use serde_json::Value;

use crate::live::Update;

/// A sink or source.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub label: String,
    /// Percent as `wpctl` shows it (100 = 0 dB).
    pub percent: u16,
    pub muted: bool,
}

/// An application's playback or recording stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub id: u32,
    pub app: String,
    pub title: String,
    pub capture: bool,
    pub percent: u16,
    pub muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioState {
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub streams: Vec<Stream>,
    pub default_sink: Option<u32>,
    pub default_source: Option<u32>,
}

/// What `pw-dump` says, before volumes are read.
#[derive(Debug, Default, PartialEq)]
pub struct Dump {
    pub sinks: Vec<(u32, String, String)>,
    pub sources: Vec<(u32, String, String)>,
    /// (id, application, title, capture)
    pub streams: Vec<(u32, String, String, bool)>,
    pub default_sink: Option<String>,
    pub default_source: Option<String>,
}

fn prop<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.pointer("/info/props")?
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty())
}

/// The node name a `default` metadata entry points at.
fn default_name(entries: &[Value], key: &str) -> Option<String> {
    let value = entries
        .iter()
        .find(|e| e.get("key").and_then(Value::as_str) == Some(key))?
        .get("value")?;
    // Normally an object; some versions store the JSON as a string.
    match value {
        Value::Object(o) => o.get("name")?.as_str().map(str::to_string),
        Value::String(s) => serde_json::from_str::<Value>(s)
            .ok()?
            .get("name")?
            .as_str()
            .map(str::to_string),
        _ => None,
    }
}

pub fn parse_dump(json: &str) -> Result<Dump, String> {
    let all: Vec<Value> =
        serde_json::from_str(json).map_err(|e| format!("pw-dump: unreadable output: {e}"))?;
    let mut d = Dump::default();
    for o in &all {
        let ty = o.get("type").and_then(Value::as_str).unwrap_or("");
        if ty.ends_with("Interface:Metadata") {
            if o.pointer("/props/metadata.name").and_then(Value::as_str) != Some("default") {
                continue;
            }
            let entries: &[Value] = o
                .get("metadata")
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice);
            d.default_sink = default_name(entries, "default.audio.sink")
                .or_else(|| default_name(entries, "default.configured.audio.sink"));
            d.default_source = default_name(entries, "default.audio.source")
                .or_else(|| default_name(entries, "default.configured.audio.source"));
            continue;
        }
        if !ty.ends_with("Interface:Node") {
            continue;
        }
        let (Some(id), Some(class)) = (o.get("id").and_then(Value::as_u64), prop(o, "media.class"))
        else {
            continue;
        };
        let id = id as u32;
        let name = prop(o, "node.name").unwrap_or("").to_string();
        let label = prop(o, "node.description")
            .or_else(|| prop(o, "node.nick"))
            .unwrap_or(&name)
            .to_string();
        match class {
            "Audio/Sink" => d.sinks.push((id, name, label)),
            "Audio/Source" => d.sources.push((id, name, label)),
            "Stream/Output/Audio" | "Stream/Input/Audio" => {
                let app = prop(o, "application.name")
                    .or_else(|| prop(o, "node.name"))
                    .unwrap_or("Unknown application")
                    .to_string();
                let title = prop(o, "media.name").unwrap_or("").to_string();
                d.streams
                    .push((id, app, title, class == "Stream/Input/Audio"));
            }
            _ => {}
        }
    }
    d.sinks.sort_by_key(|n| n.0);
    d.sources.sort_by_key(|n| n.0);
    d.streams.sort_by_key(|n| n.0);
    Ok(d)
}

/// Combine a dump with volumes (`read` returns percent and mute of a node).
pub fn assemble(d: Dump, read: impl Fn(u32) -> Option<(u16, bool)>) -> AudioState {
    let vol = |id| read(id).unwrap_or((0, false));
    let dev = |(id, name, label): (u32, String, String)| {
        let (percent, muted) = vol(id);
        Device {
            id,
            name,
            label,
            percent,
            muted,
        }
    };
    let id_of = |list: &[(u32, String, String)], name: &Option<String>| {
        let n = name.as_deref()?;
        list.iter().find(|x| x.1 == n).map(|x| x.0)
    };
    let default_sink = id_of(&d.sinks, &d.default_sink);
    let default_source = id_of(&d.sources, &d.default_source);
    AudioState {
        default_sink,
        default_source,
        sinks: d.sinks.into_iter().map(dev).collect(),
        sources: d.sources.into_iter().map(dev).collect(),
        streams: d
            .streams
            .into_iter()
            .map(|(id, app, title, capture)| {
                let (percent, muted) = vol(id);
                Stream {
                    id,
                    app,
                    title,
                    capture,
                    percent,
                    muted,
                }
            })
            .collect(),
    }
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let cmd = Cmd::tool(program)
        .map_err(|_| format!("{program} is not installed (package wireplumber/pipewire)"))?
        .args(args);
    let f = cmd
        .capture(&CancelToken::new())
        .map_err(|e| format!("{program}: {e:#}"))?;
    if f.success() {
        Ok(f.stdout_str())
    } else {
        Err(f.describe_failure(program))
    }
}

pub fn read_state() -> Result<AudioState, String> {
    let dump = parse_dump(&run("pw-dump", &[])?)?;
    Ok(assemble(dump, |id| {
        get_volume(&id.to_string()).map(|v| (v.percent, v.muted))
    }))
}

/// Volume in `wpctl`'s terms: 1.0 is 100 %, at most 150 %.
pub fn volume_arg(percent: f64) -> String {
    format!("{:.2}", (percent / 100.0).clamp(0.0, 1.5))
}

pub fn act(op: &crate::live::Op) -> Result<(), String> {
    use crate::live::Op;
    match op {
        Op::AudioDefault { id } => run("wpctl", &["set-default", &id.to_string()]).map(|_| ()),
        Op::AudioVolume { id, percent } => run(
            "wpctl",
            &[
                "set-volume",
                "-l",
                "1.5",
                &id.to_string(),
                &volume_arg(*percent),
            ],
        )
        .map(|_| ()),
        Op::AudioMute { id, on } => run(
            "wpctl",
            &["set-mute", &id.to_string(), if *on { "1" } else { "0" }],
        )
        .map(|_| ()),
        _ => Ok(()),
    }
}

/// Does a `pactl subscribe` line change what the page shows?
pub fn relevant(line: &str) -> bool {
    matches!(
        event_kind(line),
        Some("sink" | "source" | "sink-input" | "source-output" | "server")
    )
}

/// Start the reader and the `pactl subscribe` supervisor. The returned
/// sender asks for a re-read (after an action).
pub fn spawn(waker: Waker) -> mpsc::Sender<()> {
    let (kick, kicked) = mpsc::channel::<()>();
    let tx = waker.clone();
    thread::spawn(move || {
        let mut last: Option<Result<AudioState, String>> = None;
        loop {
            let cur = read_state();
            if last.as_ref() != Some(&cur) {
                if !tx.send(Update::Audio(cur.clone())) {
                    return;
                }
                last = Some(cur);
            }
            if kicked.recv().is_err() {
                return;
            }
            // A burst of events is one read.
            while kicked.try_recv().is_ok() {}
        }
    });
    let reader = kick.clone();
    thread::spawn(move || {
        supervise_pactl(
            "rot-settings",
            "sound live updates",
            move || reader.send(()).is_ok(),
            relevant,
        );
    });
    kick
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = include_str!("../../tests/pw-dump.json");

    #[test]
    fn dump_lists_devices_streams_and_defaults() {
        let d = parse_dump(DUMP).unwrap();
        assert_eq!(
            d.sinks,
            [
                (
                    45,
                    "alsa_output.pci-0000_00_1f.3.analog-stereo".to_string(),
                    "Built-in Audio Analog Stereo".to_string()
                ),
                (
                    52,
                    "alsa_output.usb-Dock.analog-stereo".to_string(),
                    "Dock Headphones".to_string()
                ),
            ]
        );
        assert_eq!(d.sources.len(), 1);
        assert_eq!(d.sources[0].2, "Built-in Audio Analog Stereo");
        assert_eq!(
            d.streams,
            [
                (70, "Firefox".to_string(), "Playback".to_string(), false),
                (71, "Discord".to_string(), "Capture".to_string(), true),
            ]
        );
        assert_eq!(
            d.default_sink.as_deref(),
            Some("alsa_output.usb-Dock.analog-stereo")
        );
        assert_eq!(
            d.default_source.as_deref(),
            Some("alsa_input.pci-0000_00_1f.3.analog-stereo")
        );
    }

    #[test]
    fn assemble_marks_defaults_and_reads_volumes() {
        let st = assemble(parse_dump(DUMP).unwrap(), |id| Some((id as u16, id == 70)));
        assert_eq!(st.default_sink, Some(52));
        assert_eq!(st.default_source, Some(46));
        assert_eq!(st.sinks[0].percent, 45);
        assert!(st.streams[0].muted);
        assert!(!st.streams[1].muted);
    }

    #[test]
    fn unreadable_or_empty_dumps() {
        assert!(parse_dump("not json").is_err());
        assert_eq!(parse_dump("[]").unwrap(), Dump::default());
        let st = assemble(Dump::default(), |_| None);
        assert_eq!(st, AudioState::default());
    }

    #[test]
    fn volume_is_capped_and_formatted() {
        assert_eq!(volume_arg(45.0), "0.45");
        assert_eq!(volume_arg(400.0), "1.50");
        assert_eq!(volume_arg(-3.0), "0.00");
    }

    #[test]
    fn only_audio_events_refresh() {
        assert!(relevant("Event 'change' on sink #52"));
        assert!(relevant("Event 'new' on sink-input #9"));
        assert!(relevant("Event 'change' on server #0"));
        assert!(!relevant("Event 'new' on client #9"));
        assert!(!relevant("Event 'change' on card #1"));
    }
}
